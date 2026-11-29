//! The SQL trace: every statement the engine issues on behalf of a query,
//! recorded as data.
//!
//! It is a test instrument.  A golden file holds, beside the answer of a
//! query, the multiset of SQL the engine sent to produce it; a refactoring
//! that claims to change nothing is checked against both.
//!
//! ## What is recorded, and where
//!
//! | Path | Recorded in |
//! |---|---|
//! | [`SqlPath::CachedRead`] | `Index::cached_load`, BEFORE the cache lookup, so a hit leaves the same record as a miss |
//! | [`SqlPath::DirectLoad`] | each read that checks out its own connection and bypasses the cache |
//! | [`SqlPath::LayerPopulate`] | `BEGIN`, the `layers` upsert, the inserts, the flag updates, `COMMIT` / `ROLLBACK`, and every read a populate closure runs on the transaction's connection |
//! | [`SqlPath::FetchMore`] | the pagination reads of `references.rs` |
//!
//! A site records with [`Traced::traced`], written into the query chain right
//! before the call that executes it, so what is rendered is the query object
//! that is executed.  The record is taken before the statement runs: a
//! statement that fails is still in the trace.
//!
//! ## Scope: one collector per query execution
//!
//! The collector is a task-local, set for the duration of one future
//! ([`SqlTrace::scope`]).  A query execution is one future polled by one
//! task: nothing on the query path spawns, and the two branches of a
//! partitioned read are joined, not spawned.  So the scope is exactly the
//! execution, parallel tests cannot see each other's statements, and no
//! signature between the entry point and the forty-odd places that issue SQL
//! has to carry a collector.  A statement issued from a task spawned inside
//! the scope would NOT be recorded.
//!
//! ## Cost when off
//!
//! With no collector in scope a site costs one thread-local read
//! (`LocalKey::try_with` returning `Err`): nothing is rendered, nothing is
//! allocated.  The trace only reads the query; it never changes SQL text,
//! binds, cache keys, the order of statements or results.

use std::future::Future;
use std::sync::{Arc, Mutex};

use diesel::connection::{Instrumentation, InstrumentationEvent};
use diesel::pg::{Pg, PgMetadataLookup, PgQueryBuilder, PgTypeMetadata};
use diesel::query_builder::bind_collector::RawBytesBindCollector;
use diesel::query_builder::{QueryBuilder, QueryFragment};

tokio::task_local! {
    static COLLECTOR: SqlTrace;
    static IN_LAYER_POPULATE: ();
}

/// Which of the engine's four ways of issuing SQL a statement took.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SqlPath {
    /// Through `Index::cached_load`.  The statement reached Postgres only on
    /// a miss; see [`SqlRecord::cache`].
    CachedRead,
    /// A read on its own pooled connection, not cached.
    DirectLoad,
    /// A statement of an ephemeral layer's transaction.
    LayerPopulate,
    /// A pagination read behind an answer already given.
    FetchMore,
}

/// Which instantiation of a read template a cached read was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CacheBranch {
    /// `cached_load` called directly: the read has no ephemeral visibility
    /// to partition.
    Plain,
    /// `cached_load_partitioned` with a chain-dependent filter: one query
    /// over roots and chain together.
    Combined,
    /// The persistent half of a partitioned read (root layers only).  It is
    /// the only half issued when the chain is empty.
    Persistent,
    /// The ephemeral half of a partitioned read (roots and chain, guarded to
    /// be disjoint from the persistent half).
    Ephemeral,
}

/// Whether the result came from the SQL result cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CacheOutcome {
    /// Served from RAM; the statement was not sent.
    Hit,
    /// Not in the cache (or the cache is disabled, or the query could not be
    /// rendered into a key); the statement was sent.
    Miss,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CacheUse {
    pub branch: CacheBranch,
    pub outcome: CacheOutcome,
}

/// One bind parameter.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SqlBind {
    /// The Postgres type the parameter is declared with, by name
    /// (`int8[]`, `text`); `oid:N` for a type this module has no name for.
    pub sql_type: String,
    /// The value as an SQL literal without its cast (`42`, `'a''b'`,
    /// `ARRAY[1,2]`, `'\xbeef'`, `NULL`), decoded from the bytes that go on
    /// the wire.
    /// A type this module cannot decode is given as `<bytes:HEX>`.
    pub value: String,
}

/// One statement.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SqlRecord {
    pub path: SqlPath,
    /// `Some` exactly when `path` is [`SqlPath::CachedRead`].
    pub cache: Option<CacheUse>,
    /// The SQL text as sent, with `$n` placeholders.
    pub sql: String,
    /// The bind parameters in placeholder order.
    pub binds: Vec<SqlBind>,
    /// Diesel's own rendering of the statement and its binds
    /// (`diesel::debug_query`, `Display`): the text a connection reports to
    /// its instrumentation when it starts the statement, and, in its `Debug`
    /// form, what the cache key is the hash of.
    pub rendered: String,
}

impl SqlRecord {
    /// Whether the statement went to Postgres (everything but a cache hit).
    pub fn was_sent(&self) -> bool {
        !matches!(
            self.cache,
            Some(CacheUse {
                outcome: CacheOutcome::Hit,
                ..
            })
        )
    }
}

#[derive(Default)]
struct Inner {
    records: Vec<SqlRecord>,
    wire: Vec<String>,
}

/// The collector of one query execution.  A handle: clones share the list.
#[derive(Clone, Default)]
pub struct SqlTrace {
    inner: Arc<Mutex<Inner>>,
}

impl SqlTrace {
    pub fn new() -> Self {
        Self::default()
    }

    /// Run `fut` with this collector installed.  Every statement the engine
    /// issues while `fut` is being polled is recorded here.
    pub async fn scope<F: Future>(&self, fut: F) -> F::Output {
        COLLECTOR.scope(self.clone(), fut).await
    }

    /// The statements recorded so far, in the order they were issued.
    pub fn records(&self) -> Vec<SqlRecord> {
        self.lock().records.clone()
    }

    /// What the connections reported starting, in order: one
    /// [`SqlRecord::rendered`]-shaped line per statement.  Filled only by
    /// connections that carry a [`WireTap`]; it is the independent witness
    /// the records are checked against.
    pub fn wire(&self) -> Vec<String> {
        self.lock().wire.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn push<Q: QueryFragment<Pg>>(
        &self,
        path: SqlPath,
        cache: Option<CacheUse>,
        query: &Q,
    ) -> usize {
        let record = render(path, cache, query);
        let mut inner = self.lock();
        inner.records.push(record);
        inner.records.len() - 1
    }
}

/// Run `fut` under a fresh collector and return what it recorded.
pub async fn collect<F: Future>(fut: F) -> (F::Output, Vec<SqlRecord>) {
    let trace = SqlTrace::new();
    let out = trace.scope(fut).await;
    let records = trace.records();
    (out, records)
}

/// Whether a collector is installed for the current execution.
#[inline]
pub fn is_on() -> bool {
    COLLECTOR.try_with(|_| ()).is_ok()
}

/// Record `query` as issued on `path`, if a collector is in scope.  Inside
/// a layer's populate transaction the path is [`SqlPath::LayerPopulate`]
/// whatever the site says: the helpers a populate closure calls with the
/// transaction's connection are shared with the direct reads.
#[inline]
pub fn record<Q: QueryFragment<Pg>>(path: SqlPath, query: &Q) {
    let _ = COLLECTOR.try_with(|trace| {
        let path = if IN_LAYER_POPULATE.try_with(|_| ()).is_ok() {
            SqlPath::LayerPopulate
        } else {
            path
        };
        trace.push(path, None, query);
    });
}

/// Record a cached read before its cache lookup.  The record starts as a
/// miss; [`mark_cache_hit`] turns it into a hit.
#[inline]
pub(crate) fn record_cached<Q: QueryFragment<Pg>>(branch: CacheBranch, query: &Q) -> Option<usize> {
    COLLECTOR
        .try_with(|trace| {
            trace.push(
                SqlPath::CachedRead,
                Some(CacheUse {
                    branch,
                    outcome: CacheOutcome::Miss,
                }),
                query,
            )
        })
        .ok()
}

#[inline]
pub(crate) fn mark_cache_hit(slot: Option<usize>) {
    let Some(slot) = slot else { return };
    let _ = COLLECTOR.try_with(|trace| {
        if let Some(CacheUse { outcome, .. }) = trace
            .lock()
            .records
            .get_mut(slot)
            .and_then(|r| r.cache.as_mut())
        {
            *outcome = CacheOutcome::Hit;
        }
    });
}

/// Run a layer's populate transaction so that everything it issues is
/// recorded as [`SqlPath::LayerPopulate`].  With the trace off this is the
/// future itself.
pub(crate) async fn in_layer_populate<F: Future>(fut: F) -> F::Output {
    if is_on() {
        IN_LAYER_POPULATE.scope((), fut).await
    } else {
        fut.await
    }
}

/// Written into a query chain right before the call that executes it:
/// `query.traced(SqlPath::DirectLoad).load(conn)`.  Returns the query
/// untouched.
pub trait Traced: Sized {
    fn traced(self, path: SqlPath) -> Self;
}

impl<Q: QueryFragment<Pg>> Traced for Q {
    #[inline]
    fn traced(self, path: SqlPath) -> Self {
        record(path, &self);
        self
    }
}

/// A connection instrumentation that reports every statement the connection
/// starts to the collector in scope ([`SqlTrace::wire`]).  Tests install it
/// on a pool to check the trace against what diesel really sent; nothing in
/// the engine installs it.
pub struct WireTap;

impl Instrumentation for WireTap {
    fn on_connection_event(&mut self, event: InstrumentationEvent<'_>) {
        if let InstrumentationEvent::StartQuery { query, .. } = event {
            let _ = COLLECTOR.try_with(|trace| {
                use std::fmt::Write;
                let mut line = String::new();
                if write!(&mut line, "{query}").is_err() {
                    line = UNRENDERABLE.to_string();
                }
                trace.lock().wire.push(line);
            });
        }
    }
}

// ============================================================================
// Rendering (only ever reached with a collector in scope)
// ============================================================================

const UNRENDERABLE: &str = "<unrenderable>";

/// First of the stand-in OIDs handed to types Postgres numbers per database
/// (`ltree`): the trace has no connection to ask, and names the type instead.
const NAMED_TYPE_OID_BASE: u32 = 0xF000_0000;

#[derive(Default)]
struct NamedTypes(Vec<String>);

impl NamedTypes {
    fn name_of(&self, oid: u32) -> Option<String> {
        let offset = oid.checked_sub(NAMED_TYPE_OID_BASE)? as usize;
        let name = self.0.get(offset / 2)?;
        Some(if offset % 2 == 0 {
            name.clone()
        } else {
            format!("{name}[]")
        })
    }
}

impl PgMetadataLookup for NamedTypes {
    fn lookup_type(&mut self, type_name: &str, schema: Option<&str>) -> PgTypeMetadata {
        let name = match schema {
            Some(schema) => format!("{schema}.{type_name}"),
            None => type_name.to_string(),
        };
        let at = match self.0.iter().position(|n| *n == name) {
            Some(at) => at,
            None => {
                self.0.push(name);
                self.0.len() - 1
            }
        };
        let oid = NAMED_TYPE_OID_BASE + 2 * at as u32;
        PgTypeMetadata::new(oid, oid + 1)
    }
}

fn render<Q: QueryFragment<Pg>>(path: SqlPath, cache: Option<CacheUse>, query: &Q) -> SqlRecord {
    use std::fmt::Write;

    let backend = Pg;
    let mut builder = PgQueryBuilder::default();
    let sql = match query.to_sql(&mut builder, &backend) {
        Ok(()) => builder.finish(),
        Err(_) => UNRENDERABLE.to_string(),
    };

    let mut types = NamedTypes::default();
    let mut collector = RawBytesBindCollector::<Pg>::new();
    let binds = match query.collect_binds(&mut collector, &mut types, &backend) {
        Ok(()) => collector
            .metadata
            .iter()
            .zip(collector.binds.iter())
            .map(|(metadata, bytes)| {
                let oid = metadata.oid().unwrap_or(0);
                SqlBind {
                    sql_type: types
                        .name_of(oid)
                        .or_else(|| type_name(oid).map(str::to_string))
                        .unwrap_or_else(|| format!("oid:{oid}")),
                    value: match bytes {
                        Some(bytes) => literal(oid, bytes),
                        None => "NULL".to_string(),
                    },
                }
            })
            .collect(),
        Err(_) => Vec::new(),
    };

    let mut rendered = String::new();
    if write!(&mut rendered, "{}", diesel::debug_query::<Pg, _>(query)).is_err() {
        rendered = UNRENDERABLE.to_string();
    }

    SqlRecord {
        path,
        cache,
        sql,
        binds,
        rendered,
    }
}

/// Names of the built-in types the engine binds.  The OIDs are fixed by
/// Postgres (`pg_type.dat`).
fn type_name(oid: u32) -> Option<&'static str> {
    Some(match oid {
        16 => "bool",
        17 => "bytea",
        20 => "int8",
        21 => "int2",
        23 => "int4",
        25 => "text",
        700 => "float4",
        701 => "float8",
        1043 => "varchar",
        1114 => "timestamp",
        1184 => "timestamptz",
        2950 => "uuid",
        3904 => "int4range",
        1000 => "bool[]",
        1001 => "bytea[]",
        1005 => "int2[]",
        1007 => "int4[]",
        1009 => "text[]",
        1015 => "varchar[]",
        1016 => "int8[]",
        1021 => "float4[]",
        1022 => "float8[]",
        _ => return None,
    })
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(2 * bytes.len());
    for byte in bytes {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn opaque(bytes: &[u8]) -> String {
    format!("<bytes:{}>", hex(bytes))
}

/// A bind's wire bytes (Postgres binary format) as an SQL literal.
fn literal(oid: u32, bytes: &[u8]) -> String {
    fn fixed<const N: usize>(bytes: &[u8]) -> Option<[u8; N]> {
        bytes.try_into().ok()
    }
    let decoded = match oid {
        16 => fixed::<1>(bytes).map(|b| (b[0] != 0).to_string()),
        21 => fixed(bytes).map(|b| i16::from_be_bytes(b).to_string()),
        23 => fixed(bytes).map(|b| i32::from_be_bytes(b).to_string()),
        20 => fixed(bytes).map(|b| i64::from_be_bytes(b).to_string()),
        700 => fixed(bytes).map(|b| f32::from_be_bytes(b).to_string()),
        701 => fixed(bytes).map(|b| f64::from_be_bytes(b).to_string()),
        25 | 1043 => std::str::from_utf8(bytes)
            .ok()
            .map(|s| format!("'{}'", s.replace('\'', "''"))),
        17 => Some(format!("'\\x{}'", hex(bytes))),
        1000 | 1001 | 1005 | 1007 | 1009 | 1015 | 1016 | 1021 | 1022 => array_literal(bytes),
        _ => None,
    };
    decoded.unwrap_or_else(|| opaque(bytes))
}

/// A one-dimensional array in Postgres binary format: dimensions, a null
/// flag, the element OID, then per dimension its length and lower bound, then
/// each element as a length (-1 for NULL) and its bytes.
fn array_literal(bytes: &[u8]) -> Option<String> {
    fn int(bytes: &[u8], at: &mut usize) -> Option<i32> {
        let word: [u8; 4] = bytes.get(*at..*at + 4)?.try_into().ok()?;
        *at += 4;
        Some(i32::from_be_bytes(word))
    }
    let mut at = 0;
    let dimensions = int(bytes, &mut at)?;
    let _has_null = int(bytes, &mut at)?;
    let element_oid = int(bytes, &mut at)? as u32;
    if dimensions == 0 {
        return Some("ARRAY[]".to_string());
    }
    if dimensions != 1 {
        return None;
    }
    let count = int(bytes, &mut at)?;
    let _lower_bound = int(bytes, &mut at)?;
    let mut elements = Vec::with_capacity(count.max(0) as usize);
    for _ in 0..count {
        let len = int(bytes, &mut at)?;
        if len < 0 {
            elements.push("NULL".to_string());
        } else {
            let element = bytes.get(at..at + len as usize)?;
            at += len as usize;
            elements.push(literal(element_oid, element));
        }
    }
    Some(format!("ARRAY[{}]", elements.join(",")))
}

// ============================================================================
// The ephemeral catalogue (golden answers only)
// ============================================================================

/// One row of an ephemeral layer, or the layer itself, described by what
/// it holds rather than by its id: the golden answers name ephemeral rows
/// this way, because their ids come from sequences every test of a run
/// shares and so differ from run to run.
#[derive(Debug, Clone, PartialEq, Eq, diesel::QueryableByName)]
pub struct EphRow {
    /// `layer`, `symbol`, `instance` or `ref`.
    #[diesel(sql_type = diesel::sql_types::Text)]
    pub kind: String,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    pub id: i64,
    /// The layer the row is in; for a layer, its parent.
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
    pub layer: Option<i64>,
    /// The symbol an instance is of, or a reference points to; for a
    /// layer, its root shard.
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
    pub symbol: Option<i64>,
    /// The rest of the row, as text (for a layer, its hash in hex).  An
    /// instance's depth-first numbers are left out: among siblings they
    /// follow the order of ids from sequences, which differs from run to run.
    #[diesel(sql_type = diesel::sql_types::Text)]
    pub content: String,
}

/// The ephemeral layers among `layer_ids` with their ancestry (parents and
/// root shards),
/// and every symbol, instance and reference they hold.  A read for the
/// golden test harness, issued outside any trace; the engine never calls it.
pub async fn eph_catalogue(index: &super::Index, layer_ids: &[i64]) -> anyhow::Result<Vec<EphRow>> {
    use diesel::sql_types::{Array, BigInt};
    use diesel_async::RunQueryDsl;
    let mut conn = index
        .pool
        .get()
        .await
        .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;
    let rows = diesel::sql_query(
        "WITH RECURSIVE chain(id) AS ( \
             SELECT id FROM index.layers WHERE id < 0 AND id = ANY($1) \
             UNION SELECT x.id FROM index.layers l JOIN chain c ON l.id = c.id \
             CROSS JOIN LATERAL unnest(ARRAY[l.parent_id, l.root_shard_id]) AS x(id) \
             WHERE x.id < 0) \
         SELECT 'layer'::text AS kind, l.id, l.parent_id AS layer, l.root_shard_id AS symbol, \
                encode(l.hash, 'hex') || ' ' || l.kind AS content \
           FROM index.layers l WHERE l.id IN (SELECT id FROM chain) \
         UNION ALL \
         SELECT 'symbol', s.id, s.layer, NULL, \
                concat_ws(' ', s.name, s.symbol_path::text, s.symbol_type, s.symbol_scope, s.leaf_name, s.folded) \
           FROM index.symbols s WHERE s.layer IN (SELECT id FROM chain) \
         UNION ALL \
         SELECT 'instance', i.id, i.layer, i.symbol, \
                concat_ws(' ', i.object_id, i.offset_range::text, i.instance_type, i.nesting_level, \
                          i.name_range::text, i.signature_range::text, i.content_range::text) \
           FROM index.symbol_instances i WHERE i.layer IN (SELECT id FROM chain) \
         UNION ALL \
         SELECT 'ref', r.id, r.layer, r.to_symbol, \
                concat_ws(' ', r.from_object, r.from_offset_range::text, r.nesting_level, r.dfs_enter, \
                          r.from_full_range::text, r.roles, r.relation) \
           FROM index.symbol_refs r WHERE r.layer IN (SELECT id FROM chain)",
    )
    .bind::<Array<BigInt>, _>(layer_ids)
    .load::<EphRow>(&mut *conn)
    .await?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel::sql_types::{Array, BigInt, Binary, Bool, Integer, Nullable, Text};

    fn sample() -> impl QueryFragment<Pg> {
        diesel::sql_query("SELECT $1, $2, $3, $4, $5, $6, $7, $8")
            .bind::<BigInt, _>(-7i64)
            .bind::<Text, _>("it's")
            .bind::<Array<BigInt>, _>(vec![1i64, 2])
            .bind::<Array<Nullable<Integer>>, _>(vec![Some(3), None])
            .bind::<Array<Text>, _>(Vec::<String>::new())
            .bind::<Nullable<Integer>, _>(None::<i32>)
            .bind::<Bool, _>(true)
            .bind::<Binary, _>(vec![0xbeu8, 0xef])
    }

    fn bind(sql_type: &str, value: &str) -> SqlBind {
        SqlBind {
            sql_type: sql_type.to_string(),
            value: value.to_string(),
        }
    }

    #[tokio::test]
    async fn a_record_holds_the_text_and_each_bind_with_its_type() {
        let ((), records) = collect(async {
            record(SqlPath::DirectLoad, &sample());
        })
        .await;
        assert_eq!(records.len(), 1);
        let r = &records[0];
        assert_eq!(r.path, SqlPath::DirectLoad);
        assert_eq!(r.cache, None);
        assert_eq!(r.sql, "SELECT $1, $2, $3, $4, $5, $6, $7, $8");
        assert_eq!(
            r.binds,
            vec![
                bind("int8", "-7"),
                bind("text", "'it''s'"),
                bind("int8[]", "ARRAY[1,2]"),
                bind("int4[]", "ARRAY[3,NULL]"),
                bind("text[]", "ARRAY[]"),
                bind("int4", "NULL"),
                bind("bool", "true"),
                bind("bytea", r"'\xbeef'"),
            ]
        );
        assert_eq!(
            r.rendered,
            diesel::debug_query::<Pg, _>(&sample()).to_string()
        );
    }

    #[tokio::test]
    async fn a_type_postgres_numbers_per_database_is_named() {
        use crate::ltree::Ltree;
        let query = diesel::sql_query("SELECT $1")
            .bind::<Ltree, _>(crate::ltree::LtreeValue::from("a.b".to_string()));
        let ((), records) = collect(async {
            record(SqlPath::DirectLoad, &query);
        })
        .await;
        assert_eq!(records[0].binds.len(), 1);
        assert_eq!(records[0].binds[0].sql_type, "ltree");
    }

    #[tokio::test]
    async fn with_no_collector_nothing_is_recorded() {
        assert!(!is_on());
        // Neither call may panic or render outside a scope.
        record(SqlPath::DirectLoad, &sample());
        let _ = sample().traced(SqlPath::FetchMore);
        assert_eq!(record_cached(CacheBranch::Plain, &sample()), None);
        mark_cache_hit(None);

        let trace = SqlTrace::new();
        assert!(trace.records().is_empty());
        trace.scope(async { assert!(is_on()) }).await;
        assert!(!is_on());
    }

    #[tokio::test]
    async fn a_cached_read_is_a_miss_until_marked_a_hit() {
        let ((), records) = collect(async {
            let first = record_cached(CacheBranch::Combined, &sample());
            let second = record_cached(CacheBranch::Persistent, &sample());
            mark_cache_hit(second);
            assert_eq!((first, second), (Some(0), Some(1)));
        })
        .await;
        let cache: Vec<_> = records.iter().map(|r| r.cache.unwrap()).collect();
        assert_eq!(
            cache,
            vec![
                CacheUse {
                    branch: CacheBranch::Combined,
                    outcome: CacheOutcome::Miss
                },
                CacheUse {
                    branch: CacheBranch::Persistent,
                    outcome: CacheOutcome::Hit
                },
            ]
        );
        assert!(records[0].was_sent() && !records[1].was_sent());
        assert!(records.iter().all(|r| r.path == SqlPath::CachedRead));
    }

    #[tokio::test]
    async fn inside_a_populate_every_statement_is_a_populate_statement() {
        let ((), records) = collect(async {
            record(SqlPath::DirectLoad, &sample());
            in_layer_populate(async { record(SqlPath::DirectLoad, &sample()) }).await;
            record(SqlPath::FetchMore, &sample());
        })
        .await;
        let paths: Vec<_> = records.iter().map(|r| r.path).collect();
        assert_eq!(
            paths,
            vec![
                SqlPath::DirectLoad,
                SqlPath::LayerPopulate,
                SqlPath::FetchMore
            ]
        );
    }

    #[tokio::test]
    async fn two_executions_at_once_keep_their_statements_apart() {
        let one = diesel::sql_query("SELECT 1");
        let two = diesel::sql_query("SELECT 2");
        let (a, b) = tokio::join!(
            collect(async {
                tokio::task::yield_now().await;
                record(SqlPath::DirectLoad, &one);
                tokio::task::yield_now().await;
                record(SqlPath::DirectLoad, &one);
            }),
            collect(async {
                record(SqlPath::DirectLoad, &two);
                tokio::task::yield_now().await;
                record(SqlPath::DirectLoad, &two);
            }),
        );
        assert!(a.1.iter().all(|r| r.sql == "SELECT 1") && a.1.len() == 2);
        assert!(b.1.iter().all(|r| r.sql == "SELECT 2") && b.1.len() == 2);
    }
}
