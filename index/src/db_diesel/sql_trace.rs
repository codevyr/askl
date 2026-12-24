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
//! A site records with [`record`] (or [`record_limited`]) right before the
//! call that executes it, so what is rendered is the query object that is
//! executed, and sends the statement through the returned slot's
//! [`TraceSlot::time`]:
//!
//! ```text
//! let query = /* … */;
//! let rows = sql_trace::record(SqlPath::DirectLoad, &query)
//!     .time(query.load(&mut *conn))
//!     .await?;
//! ```
//!
//! The record is taken before the statement runs: a statement that fails is
//! still in the trace.
//!
//! ## How long a statement took
//!
//! [`SqlRecord::took_us`]: microseconds, an integer, read from the monotonic
//! clock around the future that sends the statement and collects its rows,
//! on every path the same way: a direct load, a read of the populate
//! transaction and a fetch-more read from the call on a connection already
//! in hand to its rows; a cached read from its cache lookup to its rows,
//! so a hit is near zero and a miss counts the lookup and the load, but not
//! the wait for a pooled connection between them.  It is the time the engine
//! waited, not Postgres' execution time: a statement whose task was not
//! polled at once counts that too.  The statements of one request run
//! concurrently: their sum is not the request's time, which whoever
//! installed the collector measures (the trace log's head line,
//! `format=explain`).  The time is read only for the trace: it enters no
//! SQL, no bind, no cache key, no layer key and nothing the golden files
//! compare.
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
//! ## Who a statement was issued for
//!
//! The executor runs the work of each query statement as a future of its
//! own (its layers, each probe, its reads)
//! and wraps it in [`issued_for`], which sets an [`Issuer`] task-local for
//! that future alone.  Every statement recorded while it is polled carries
//! that issuer ([`SqlRecord::issuer`]); one issued outside every such
//! future (the root layers, the assembly of a response) carries none.
//! Futures joined in one task each see their own issuer: a task-local
//! scope is set for each poll of the future it wraps.
//!
//! ## The reads in flight
//!
//! [`issued_for`] is also the one place every piece of a statement's work
//! passes through, so it keeps the record of which of them are running
//! ([`ReadsInFlight`], unit N11): a future issued for a statement is in
//! flight from its first poll until it returns or is dropped.  The record is
//! a task-local of its own, installed by the execution
//! ([`ReadsInFlight::scope`]) whether a trace is collected or not; with none
//! in scope nothing is recorded.  Work issued for no statement (the notices,
//! the answer) is not recorded.
//!
//! ## Cost when off
//!
//! With no collector in scope a site costs one thread-local read
//! (`LocalKey::try_with` returning `Err`): nothing is rendered, nothing is
//! allocated, [`issued_for`] installs no scope, and [`TraceSlot::time`] on
//! the empty slot awaits the statement's future without reading the clock.  The trace only reads
//! the query; it never changes SQL text, binds, cache keys, the order of
//! statements or results.

use std::future::Future;
use std::sync::{Arc, Mutex};

use diesel::connection::{Instrumentation, InstrumentationEvent};
use diesel::pg::{Pg, PgMetadataLookup, PgQueryBuilder, PgTypeMetadata};
use diesel::query_builder::bind_collector::RawBytesBindCollector;
use diesel::query_builder::{QueryBuilder, QueryFragment};

pub use super::read_limit::ReadLimit;

tokio::task_local! {
    static COLLECTOR: SqlTrace;
    static IN_LAYER_POPULATE: ();
    static ISSUER: Issuer;
    static IN_FLIGHT: ReadsInFlight;
}

/// What the engine was doing, and for which statement of the query, when
/// it issued a statement: set around the future that does it
/// ([`issued_for`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Issuer {
    /// The query statement, by the engine's identity for it
    /// (`askld::execution_context::statement_key`); `None` for work done
    /// for the answer as a whole.
    pub statement: Option<usize>,
    pub step: Step,
}

/// The part of the execution a statement was issued in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Step {
    /// Materialising the statement's ephemeral layers (phase M).
    Materialise,
    /// One cardinality probe of the statement: its position among the
    /// request's probes, in the order they are settled.
    Probe(usize),
    /// The statement's own read (phase R).
    Read,
    /// The warnings and notices said once every statement has run.
    Notices,
    /// The edges and the containment drawn between the answer's rows.
    Answer,
    /// One read of a compiled core (unit A4, `read/compiled.rs`): its
    /// position among the request's compiled reads.
    Compiled(usize),
    /// The rows a compiled read kept of the statement, read back with what
    /// the rest of the engine consumes of them (unit A4c): the position of
    /// that compiled read.
    CompiledRows(usize),
    /// Whether an empty compiled core would match with `symbol` written on
    /// the statement (unit M4, `CoreRead::with_symbol`): the position of
    /// that core's compiled read.
    Marked(usize),
    /// Whether an empty compiled core would match were one of its `no`
    /// lines not tested (`CoreRead::without_no_line`): the position of that
    /// core's compiled read.
    Spared(usize),
    /// A count of a walk from the statement, made to choose a compiled
    /// core's root (unit A4d): its position among the request's counts.
    Count(usize),
    /// The rows of a label use, given by its label's statement and filtered
    /// by the use's own words (unit C1): the operand read placed
    /// `stage=before`.
    Given,
    /// An optional statement's read from the final rows of its neighbour
    /// toward its core, named by its identity as [`Issuer::statement`] is
    /// (unit O1b): the read placed `stage=after`.
    After(usize),
    /// A stage of a core too big for one read (unit G1a): one statement
    /// read by itself, bound by its whole neighbours; the stage read's
    /// position among the request's stage reads.
    Stage(usize),
}

/// Run `fut` as work done for `issuer`: what it records carries it.  With
/// no collector in scope this is the future itself.
///
/// Whether a collector is in scope is asked when the future is made, which
/// is in the task, and the collector's scope, that awaits it.  Not an `async
/// fn`: one would hold `fut` twice, as its argument and inside the scope, and
/// so double every future it wraps, and the frame of each poll that makes
/// one, in a debug build (all_tests's `a_query_at_the_nesting_limit_runs`).
///
/// Work issued for a statement is also recorded in flight while it runs,
/// when a record is in scope ([`ReadsInFlight`]).
pub fn issued_for<F: Future>(issuer: Issuer, fut: F) -> impl Future<Output = F::Output> {
    let traced = if is_on() {
        futures::future::Either::Left(ISSUER.scope(issuer, fut))
    } else {
        futures::future::Either::Right(fut)
    };
    let record = issuer
        .statement
        .and_then(|_| IN_FLIGHT.try_with(ReadsInFlight::clone).ok());
    match record {
        Some(record) => futures::future::Either::Left(InFlight {
            record,
            issuer,
            started: None,
            fut: Box::pin(traced),
        }),
        None => futures::future::Either::Right(traced),
    }
}

/// THE READS IN FLIGHT (unit N11): the work issued for a statement of one
/// execution ([`issued_for`]) that has started and not ended, in the order
/// it started.  The reads of one phase run at once (joined, not spawned), so
/// several can be in flight; one that returned, failed or was dropped is
/// not.  A clone is the same record: the execution installs one
/// ([`Self::scope`]) and whoever stops it reads it.
#[derive(Debug, Clone, Default)]
pub struct ReadsInFlight(Arc<Mutex<InFlightReads>>);

#[derive(Debug, Default)]
struct InFlightReads {
    /// The number the next read to start is given.
    next: u64,
    /// The reads in flight, by the number they started with: ascending.
    reads: Vec<(u64, Issuer)>,
}

impl ReadsInFlight {
    /// Run `fut` with this record installed: the work issued for a statement
    /// while `fut` is polled is recorded here while it runs.  Not an `async
    /// fn`, for the reason [`issued_for`] is not.
    pub fn scope<F: Future>(&self, fut: F) -> impl Future<Output = F::Output> {
        IN_FLIGHT.scope(self.clone(), fut)
    }

    /// The work in flight, in the order it started.
    pub fn issuers(&self) -> Vec<Issuer> {
        self.lock()
            .reads
            .iter()
            .map(|(_, issuer)| *issuer)
            .collect()
    }

    /// The work in flight that started first.
    pub fn first(&self) -> Option<Issuer> {
        self.lock().reads.first().map(|(_, issuer)| *issuer)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, InFlightReads> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn start(&self, issuer: Issuer) -> u64 {
        let mut reads = self.lock();
        let number = reads.next;
        reads.next += 1;
        reads.reads.push((number, issuer));
        number
    }

    fn end(&self, number: u64) {
        self.lock().reads.retain(|(n, _)| *n != number);
    }
}

/// A future issued for a statement, in [`ReadsInFlight`] from its first poll
/// until it returns or is dropped.  The work is boxed, so this future is
/// `Unpin` and is polled without unsafe code.
struct InFlight<F: Future> {
    record: ReadsInFlight,
    issuer: Issuer,
    /// Its number in the record while it is in flight.
    started: Option<u64>,
    fut: std::pin::Pin<Box<F>>,
}

impl<F: Future> Future for InFlight<F> {
    type Output = F::Output;

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<F::Output> {
        if self.started.is_none() {
            let number = self.record.start(self.issuer);
            self.started = Some(number);
        }
        let polled = self.fut.as_mut().poll(cx);
        if polled.is_ready() {
            if let Some(number) = self.started.take() {
                self.record.end(number);
            }
        }
        polled
    }
}

impl<F: Future> Drop for InFlight<F> {
    fn drop(&mut self) {
        if let Some(number) = self.started.take() {
            self.record.end(number);
        }
    }
}

fn current_issuer() -> Option<Issuer> {
    ISSUER.try_with(|issuer| *issuer).ok()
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
    /// The persistent half of a partitioned read (root layers only).  It is
    /// the only half issued when the chain is empty.
    Persistent,
    /// The ephemeral half of a partitioned read: one arm per member, each
    /// driven from the chain's rows, disjoint from the persistent half.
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

/// The `LIMIT` a read is written with, as the engine applies it, and what
/// the read returned against it.
///
/// The limit is the site's own [`ReadLimit`], the value it bound and tests
/// its rows against, so the trace says "cut" by the engine's comparison
/// ([`ReadLimit::is_cut`]) and cannot disagree with it.
///
/// Only a read whose row count the engine compares with its limit carries
/// one: the reads that decide `capped`, a family's `Cut`, a probe's
/// `Capped`, a page's `has_more`, a capped count.  A `LIMIT 1` that only
/// asks whether a row exists, and a `LIMIT` inside a bounded `WITH` step
/// (whose overflow the statement reports by a row of its own, see
/// `relation::Relation::bounded`), are not cuts and carry none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TracedLimit {
    /// The limit the site applied (`read_cap + 1`, a page size + 1, ...).
    pub limit: ReadLimit,
    /// Whether the select this `LIMIT` closes has an `ORDER BY` of its own
    /// (see [`limit_is_ordered`]).  It says that an order is written, not
    /// that the order is total: a cut read ordered by a key with ties still
    /// returns an arbitrary subset among the tied rows.
    pub ordered: bool,
    /// What the read returned: its rows, or for a capped count the count.
    /// `None` until the statement has run, and for one that failed.
    pub rows: Option<usize>,
}

/// A read that returned as many rows as its limit: it stopped short, and
/// which rows it kept is up to the plan unless its select orders them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Cut {
    /// The select the `LIMIT` closes has an `ORDER BY`.
    Ordered,
    /// It has none: the subset is whatever the plan reached first.
    Unordered,
}

impl Cut {
    /// The word the trace log and the golden files print.
    pub fn word(self) -> &'static str {
        match self {
            Cut::Ordered => "ordered",
            Cut::Unordered => "unordered",
        }
    }
}

impl SqlPath {
    /// The word the trace log and the explanation print.
    pub fn word(self) -> &'static str {
        match self {
            SqlPath::CachedRead => "cached_read",
            SqlPath::DirectLoad => "direct_load",
            SqlPath::LayerPopulate => "layer_populate",
            SqlPath::FetchMore => "fetch_more",
        }
    }
}

impl CacheBranch {
    /// The word the trace log and the explanation print.
    pub fn word(self) -> &'static str {
        match self {
            CacheBranch::Plain => "plain",
            CacheBranch::Persistent => "persistent",
            CacheBranch::Ephemeral => "ephemeral",
        }
    }
}

impl CacheOutcome {
    /// The word the trace log and the explanation print.
    pub fn word(self) -> &'static str {
        match self {
            CacheOutcome::Hit => "hit",
            CacheOutcome::Miss => "miss",
        }
    }
}

/// How many hex digits of a text's SHA-256 name its shape
/// ([`SqlRecord::shape`]).
pub const SHAPE_HASH_LEN: usize = 16;

/// One statement.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SqlRecord {
    pub path: SqlPath,
    /// `Some` exactly when `path` is [`SqlPath::CachedRead`].
    pub cache: Option<CacheUse>,
    /// The SQL text as sent, with `$n` placeholders.
    pub sql: String,
    /// The bind parameters in placeholder order; empty when the collector
    /// renders only what the explanation prints ([`collect_here`] with no
    /// collector in scope).
    pub binds: Vec<SqlBind>,
    /// Diesel's own rendering of the statement and its binds
    /// (`diesel::debug_query`, `Display`): the text a connection reports to
    /// its instrumentation when it starts the statement, and, in its `Debug`
    /// form, what the cache key is the hash of.  Blank where `binds` is
    /// empty for that reason.
    pub rendered: String,
    /// The limit the site declared, for a read that can be cut.
    pub limit: Option<TracedLimit>,
    /// Who it was issued for ([`issued_for`]); `None` outside every
    /// issuer's future.
    pub issuer: Option<Issuer>,
    /// How long the statement took, in microseconds, as the engine waited
    /// for it ([`TraceSlot::time`]): from the moment it was issued on a
    /// connection already in hand to the moment its rows were (for a cached
    /// read, the cache lookup as well, so a hit is near zero; the checkout of
    /// a connection is not counted).  `None` for a statement whose future
    /// never finished (dropped, or the request timed out).  Never part of
    /// what the golden files compare, nor of any key.
    pub took_us: Option<u64>,
}

impl SqlRecord {
    /// The statement's shape: the first [`SHAPE_HASH_LEN`] hex digits of
    /// the SHA-256 of its text, binds left out.  The golden files, the
    /// explanation and the kernel plan corpus (`perf/`) name a statement by
    /// it.
    pub fn shape(&self) -> String {
        use sha2::{Digest, Sha256};
        use std::fmt::Write;
        let mut out = String::with_capacity(SHAPE_HASH_LEN);
        for byte in Sha256::digest(self.sql.as_bytes()).iter() {
            let _ = write!(out, "{byte:02x}");
        }
        out.truncate(SHAPE_HASH_LEN);
        out
    }

    /// The LRU touch of the layers a statement found: issued only when some
    /// layer was found rather than created, which depends on what ran
    /// before.
    pub fn is_layer_touch(&self) -> bool {
        self.sql
            .starts_with("UPDATE \"index\".\"layers\" SET \"last_used\"")
            || self.sql.starts_with("UPDATE \"layers\" SET \"last_used\"")
    }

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

    /// Whether this read was cut: it returned as many rows as its limit
    /// (the comparison the engine makes, [`ReadLimit::is_cut`]).  A hit is
    /// judged by the rows the cache held, which are the rows the miss
    /// returned.
    pub fn cut(&self) -> Option<Cut> {
        let limit = self.limit?;
        let rows = limit.rows?;
        limit.limit.is_cut(rows).then_some(if limit.ordered {
            Cut::Ordered
        } else {
            Cut::Unordered
        })
    }
}

#[derive(Default)]
struct Inner {
    records: Vec<SqlRecord>,
    wire: Vec<String>,
}

/// What a collector renders of each statement it records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Detail {
    /// Everything: the binds as literals and diesel's own rendering too
    /// (the golden files, the operator's trace log).
    #[default]
    Full,
    /// What the explanation prints: the text, path, cache use and limit
    /// (whether the `LIMIT` is ordered is still read from the bind it names);
    /// [`SqlRecord::binds`] empty and [`SqlRecord::rendered`] blank.
    Shapes,
}

/// The collector of one query execution.  A handle: clones share the list.
#[derive(Clone, Default)]
pub struct SqlTrace {
    inner: Arc<Mutex<Inner>>,
    detail: Detail,
}

impl SqlTrace {
    /// A collector that renders everything of each statement.
    pub fn new() -> Self {
        Self::default()
    }

    /// A collector that renders only what the explanation prints
    /// ([`Detail::Shapes`]).
    fn shapes() -> Self {
        Self {
            detail: Detail::Shapes,
            ..Self::default()
        }
    }

    /// Run `fut` with this collector installed.  Every statement the engine
    /// issues while `fut` is being polled is recorded here.  Not an `async
    /// fn`, for the reason [`issued_for`] is not.
    pub fn scope<F: Future>(&self, fut: F) -> impl Future<Output = F::Output> {
        COLLECTOR.scope(self.clone(), fut)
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
        limit: Option<ReadLimit>,
    ) -> usize {
        let record = render(path, cache, query, limit, self.detail);
        let mut inner = self.lock();
        inner.records.push(record);
        inner.records.len() - 1
    }
}

/// Where a recorded statement is in its collector, for what is learnt about
/// it after it ran.  `None` when no collector is in scope.
#[derive(Debug, Clone, Copy, Default)]
pub struct TraceSlot(Option<usize>);

impl TraceSlot {
    /// Run `fut`, the call that sends the recorded statement and collects
    /// its rows, and add the time it took to the statement's
    /// [`SqlRecord::took_us`].  The clock is read when `fut` is first polled
    /// and when it is done, so what is counted is what the engine waited
    /// for, including the time the task was not polled.  A slot timed twice
    /// (a cached read's lookup, then its load on a miss) sums the two.
    ///
    /// With no collector in scope (the slot is empty) this is `fut` itself:
    /// the clock is not read.
    pub async fn time<F: Future>(self, fut: F) -> F::Output {
        let Some(at) = self.0 else {
            return fut.await;
        };
        let started = std::time::Instant::now();
        let out = fut.await;
        add_time(at, started);
        out
    }

    /// [`TraceSlot::time`] for work done without awaiting (a cache lookup).
    pub fn time_call<R>(self, f: impl FnOnce() -> R) -> R {
        let Some(at) = self.0 else {
            return f();
        };
        let started = std::time::Instant::now();
        let out = f();
        add_time(at, started);
        out
    }
}

/// Add the time since `started` to the record at `at`.
fn add_time(at: usize, started: std::time::Instant) {
    let took = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let _ = COLLECTOR.try_with(|trace| {
        if let Some(record) = trace.lock().records.get_mut(at) {
            record.took_us = Some(record.took_us.unwrap_or(0).saturating_add(took));
        }
    });
}

/// Run `fut` under a fresh collector and return what it recorded.
pub async fn collect<F: Future>(fut: F) -> (F::Output, Vec<SqlRecord>) {
    let trace = SqlTrace::new();
    let out = trace.scope(fut).await;
    let records = trace.records();
    (out, records)
}

/// Run `fut` and return what it recorded: under the collector already in
/// scope when there is one (whoever installed it sees the statements as
/// well, rendered as it renders them), else under a fresh one that renders
/// only what the explanation prints: no bind, no `debug_query` text
/// ([`Detail::Shapes`]).
pub async fn collect_here<F: Future>(fut: F) -> (F::Output, Vec<SqlRecord>) {
    match COLLECTOR.try_with(SqlTrace::clone) {
        Ok(trace) => {
            let before = trace.lock().records.len();
            let out = fut.await;
            let records = trace.lock().records[before..].to_vec();
            (out, records)
        }
        Err(_) => {
            let trace = SqlTrace::shapes();
            let out = trace.scope(fut).await;
            let records = trace.records();
            (out, records)
        }
    }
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
///
/// Send the statement through the returned slot's [`TraceSlot::time`]:
/// `sql_trace::record(path, &query).time(query.load(conn)).await`.
#[inline]
pub fn record<Q: QueryFragment<Pg>>(path: SqlPath, query: &Q) -> TraceSlot {
    TraceSlot(
        COLLECTOR
            .try_with(|trace| {
                let path = if IN_LAYER_POPULATE.try_with(|_| ()).is_ok() {
                    SqlPath::LayerPopulate
                } else {
                    path
                };
                trace.push(path, None, query, None)
            })
            .ok(),
    )
}

/// [`record`] for a read that can be cut: `limit` is the `LIMIT` the site
/// applied and compares the rows with.  Send it through the slot's
/// [`TraceSlot::time`] and tell the trace what came back with [`note_rows`]
/// on the slot.
#[inline]
pub fn record_limited<Q: QueryFragment<Pg>>(
    path: SqlPath,
    query: &Q,
    limit: ReadLimit,
) -> TraceSlot {
    TraceSlot(
        COLLECTOR
            .try_with(|trace| {
                let path = if IN_LAYER_POPULATE.try_with(|_| ()).is_ok() {
                    SqlPath::LayerPopulate
                } else {
                    path
                };
                trace.push(path, None, query, Some(limit))
            })
            .ok(),
    )
}

/// What a read recorded with a limit returned: its row count (for a capped
/// count, the count).  Does nothing for a read recorded without a limit.
#[inline]
pub fn note_rows(slot: TraceSlot, rows: usize) {
    let Some(slot) = slot.0 else { return };
    let _ = COLLECTOR.try_with(|trace| {
        if let Some(limit) = trace
            .lock()
            .records
            .get_mut(slot)
            .and_then(|r| r.limit.as_mut())
        {
            limit.rows = Some(rows);
        }
    });
}

/// Record a cached read before its cache lookup.  The record starts as a
/// miss; [`mark_cache_hit`] turns it into a hit.  `limit` as in
/// [`record_limited`].
#[inline]
pub(crate) fn record_cached<Q: QueryFragment<Pg>>(
    branch: CacheBranch,
    query: &Q,
    limit: Option<ReadLimit>,
) -> TraceSlot {
    TraceSlot(
        COLLECTOR
            .try_with(|trace| {
                trace.push(
                    SqlPath::CachedRead,
                    Some(CacheUse {
                        branch,
                        outcome: CacheOutcome::Miss,
                    }),
                    query,
                    limit,
                )
            })
            .ok(),
    )
}

#[inline]
pub(crate) fn mark_cache_hit(slot: TraceSlot) {
    let Some(slot) = slot.0 else { return };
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

fn render<Q: QueryFragment<Pg>>(
    path: SqlPath,
    cache: Option<CacheUse>,
    query: &Q,
    limit: Option<ReadLimit>,
    detail: Detail,
) -> SqlRecord {
    use std::fmt::Write;

    let backend = Pg;
    let mut builder = PgQueryBuilder::default();
    let sql = match query.to_sql(&mut builder, &backend) {
        Ok(()) => builder.finish(),
        Err(_) => UNRENDERABLE.to_string(),
    };

    let mut types = NamedTypes::default();
    let mut collector = RawBytesBindCollector::<Pg>::new();
    // Each bind's type OID and wire bytes, in placeholder order.
    let raw: Vec<(u32, Option<&[u8]>)> =
        match query.collect_binds(&mut collector, &mut types, &backend) {
            Ok(()) => collector
                .metadata
                .iter()
                .zip(collector.binds.iter())
                .map(|(metadata, bytes)| (metadata.oid().unwrap_or(0), bytes.as_deref()))
                .collect(),
            Err(_) => Vec::new(),
        };
    let binds = match detail {
        Detail::Shapes => Vec::new(),
        Detail::Full => raw
            .iter()
            .map(|&(oid, bytes)| SqlBind {
                sql_type: types
                    .name_of(oid)
                    .or_else(|| type_name(oid).map(str::to_string))
                    .unwrap_or_else(|| format!("oid:{oid}")),
                value: match bytes {
                    Some(bytes) => literal(oid, bytes),
                    None => "NULL".to_string(),
                },
            })
            .collect(),
    };

    let mut rendered = String::new();
    if detail == Detail::Full
        && write!(&mut rendered, "{}", diesel::debug_query::<Pg, _>(query)).is_err()
    {
        rendered = UNRENDERABLE.to_string();
    }

    let issuer = current_issuer();
    let limit = limit.map(|limit| {
        // The bind a `LIMIT $n` names, as an integer: decoded alone, the
        // value its literal would hold.
        let bound = |at: usize| {
            let &(oid, bytes) = raw.get(at)?;
            literal(oid, bytes?).parse().ok()
        };
        let ordered = limit_is_ordered(&sql, bound, limit.get());
        debug_assert!(
            ordered.is_some(),
            "a read declared with LIMIT {} has no such LIMIT in its text: {sql}",
            limit.get()
        );
        TracedLimit {
            limit,
            ordered: ordered.unwrap_or(false),
            rows: None,
        }
    });

    SqlRecord {
        path,
        cache,
        sql,
        binds,
        rendered,
        limit,
        issuer,
        took_us: None,
    }
}

// ============================================================================
// Whether a LIMIT is ordered
// ============================================================================

/// One thing [`limit_is_ordered`] looks for, where it was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Clause {
    Select,
    OrderBy,
    /// `LIMIT <value>`: the value when it is a number or a bound integer.
    Limit(Option<i64>),
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// `word` at `at` in `bytes`, standing alone (no word byte on either side).
fn keyword_at(bytes: &[u8], at: usize, word: &[u8]) -> bool {
    bytes.get(at..at + word.len()) == Some(word)
        && (at == 0 || !is_word_byte(bytes[at - 1]))
        && bytes.get(at + word.len()).is_none_or(|b| !is_word_byte(*b))
}

/// The value after `LIMIT` at `at`: digits, or `$n` resolved by `bound`
/// (the integer value of the bind at a 0-based place).
fn limit_value(bytes: &[u8], mut at: usize, bound: &impl Fn(usize) -> Option<i64>) -> Option<i64> {
    while bytes.get(at) == Some(&b' ') {
        at += 1;
    }
    let placeholder = bytes.get(at) == Some(&b'$');
    if placeholder {
        at += 1;
    }
    let start = at;
    while bytes.get(at).is_some_and(u8::is_ascii_digit) {
        at += 1;
    }
    let number: i64 = std::str::from_utf8(&bytes[start..at]).ok()?.parse().ok()?;
    if placeholder {
        bound(usize::try_from(number).ok()?.checked_sub(1)?)
    } else {
        Some(number)
    }
}

/// Whether the select closed by the read's `LIMIT <limit>` orders its rows.
///
/// The site says which limit it applied; this finds it in the text: the LAST
/// `LIMIT` whose value is `limit` (a literal, or a `$n` whose bind is it).
/// A select's `LIMIT` is its last clause, so everything a subquery of that
/// select holds is written before it, and the bounded `WITH` steps of the
/// statement are written before its main query: the last one is the one
/// that cuts what the statement returns.  The `ORDER BY` that orders it is
/// in the same parenthesised group, after that group's last `SELECT`
/// before the `LIMIT` (an `ORDER BY` of a window, a subquery or a `WITH`
/// step is inside parentheses of its own and does not count).  Quoted text
/// ('...' and "...") is skipped.
///
/// `None` when no `LIMIT` with that value is in the text: the site declared
/// a limit its statement does not have.
fn limit_is_ordered(sql: &str, bound: impl Fn(usize) -> Option<i64>, limit: i64) -> Option<bool> {
    let bytes = sql.as_bytes();
    let mut clauses: Vec<(usize, Clause)> = Vec::new();
    let mut groups: Vec<usize> = vec![0];
    let mut next_group = 1;
    let mut quote: Option<u8> = None;
    let mut at = 0;
    while at < bytes.len() {
        let b = bytes[at];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            at += 1;
            continue;
        }
        let group = *groups.last().unwrap_or(&0);
        match b {
            b'\'' | b'"' => quote = Some(b),
            b'(' => {
                groups.push(next_group);
                next_group += 1;
            }
            b')' => {
                if groups.len() > 1 {
                    groups.pop();
                }
            }
            _ if keyword_at(bytes, at, b"SELECT") => clauses.push((group, Clause::Select)),
            _ if keyword_at(bytes, at, b"ORDER")
                && bytes.get(at + 5..at + 9) == Some(b" BY ".as_slice()) =>
            {
                clauses.push((group, Clause::OrderBy))
            }
            _ if keyword_at(bytes, at, b"LIMIT") => {
                clauses.push((group, Clause::Limit(limit_value(bytes, at + 5, &bound))))
            }
            _ => {}
        }
        at += 1;
    }
    let at_limit = clauses
        .iter()
        .rposition(|(_, c)| *c == Clause::Limit(Some(limit)))?;
    let group = clauses[at_limit].0;
    let ordered = clauses[..at_limit]
        .iter()
        .rev()
        .filter(|(g, _)| *g == group)
        .take_while(|(_, c)| *c != Clause::Select)
        .any(|(_, c)| *c == Clause::OrderBy);
    Some(ordered)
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

    /// AN ID IS BOUND AS THE INTEGER IT WRAPS.  For each of the four row
    /// ids, a statement that binds it (alone, as an array, and through
    /// `eq_any`) renders the same text, the same binds with the same types
    /// and values, the same `debug_query` text and the same SQL-cache key as
    /// the statement that binds the integer.  No database.
    #[test]
    fn each_row_id_binds_as_the_integer_it_wraps() {
        use crate::db_diesel::CacheKey;
        use crate::schema_diesel::{objects, symbol_instances, symbol_refs, symbols};
        use crate::symbols::{FileId, ReferenceId, SymbolId, SymbolInstanceId};
        use diesel::{ExpressionMethods, QueryDsl};

        fn same<A: QueryFragment<Pg>, B: QueryFragment<Pg>>(typed: &A, raw: &B) -> SqlRecord {
            let (typed_record, raw_record) = (
                render(SqlPath::DirectLoad, None, typed, None, Detail::Full),
                render(SqlPath::DirectLoad, None, raw, None, Detail::Full),
            );
            assert_eq!(typed_record, raw_record);
            assert_eq!(
                CacheKey::for_query::<(), _>(typed),
                CacheKey::for_query::<(), _>(raw)
            );
            typed_record
        }

        // An int8 id: alone, as an array, and as the `eq_any` of its column.
        macro_rules! int8_id {
            ($id:ident, $table:ident) => {{
                let one = same(
                    &diesel::sql_query("SELECT $1").bind::<BigInt, _>($id::new(-7)),
                    &diesel::sql_query("SELECT $1").bind::<BigInt, _>(-7i64),
                );
                assert_eq!(one.binds, vec![bind("int8", "-7")]);
                let many = same(
                    &diesel::sql_query("SELECT $1").bind::<Array<BigInt>, _>(vec![
                        $id::new(3),
                        $id::new(-5),
                        $id::new(3),
                    ]),
                    &diesel::sql_query("SELECT $1").bind::<Array<BigInt>, _>(vec![3i64, -5, 3]),
                );
                assert_eq!(many.binds, vec![bind("int8[]", "ARRAY[3,-5,3]")]);
                assert!(
                    many.rendered.ends_with("-- binds: [[3, -5, 3]]"),
                    "{}",
                    many.rendered
                );
                let column = same(
                    &$table::table
                        .filter($table::id.eq_any(vec![$id::new(2), $id::new(1)]))
                        .select($table::id),
                    &$table::table
                        .filter($table::id.eq_any(vec![2i64, 1]))
                        .select($table::id),
                );
                assert_eq!(column.binds, vec![bind("int8[]", "ARRAY[2,1]")]);
            }};
        }
        int8_id!(SymbolId, symbols);
        int8_id!(SymbolInstanceId, symbol_instances);
        int8_id!(ReferenceId, symbol_refs);

        // An object id is an int4.
        let one = same(
            &diesel::sql_query("SELECT $1").bind::<Integer, _>(FileId::new(9)),
            &diesel::sql_query("SELECT $1").bind::<Integer, _>(9i32),
        );
        assert_eq!(one.binds, vec![bind("int4", "9")]);
        let column = same(
            &objects::table
                .filter(objects::id.eq_any(vec![FileId::new(4), FileId::new(4)]))
                .select(objects::id),
            &objects::table
                .filter(objects::id.eq_any(vec![4i32, 4]))
                .select(objects::id),
        );
        assert_eq!(column.binds, vec![bind("int4[]", "ARRAY[4,4]")]);

        // The fragments' own bind of instance ids, beside a layer bind.
        use crate::db_diesel::mixins::EphSqlFragment;
        let fragment = EphSqlFragment::<Bool>::builder()
            .sql("x.id = ANY(")
            .bind(SymbolInstanceId::all([8, 6]))
            .sql(")")
            .build();
        let raw = diesel::sql_query("x.id = ANY($1)").bind::<Array<BigInt>, _>(vec![8i64, 6]);
        assert_eq!(
            render(SqlPath::DirectLoad, None, &fragment, None, Detail::Full).binds,
            render(SqlPath::DirectLoad, None, &raw, None, Detail::Full).binds
        );
        assert_eq!(
            diesel::debug_query::<Pg, _>(&fragment).to_string(),
            diesel::debug_query::<Pg, _>(&raw).to_string()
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
        assert_eq!(record(SqlPath::FetchMore, &sample()).0, None);
        assert_eq!(record_cached(CacheBranch::Plain, &sample(), None).0, None);
        mark_cache_hit(TraceSlot::default());
        assert_eq!(TraceSlot::default().time(async { 7 }).await, 7);
        note_rows(
            record_limited(SqlPath::DirectLoad, &sample(), ReadLimit::rows(1)),
            1,
        );

        let trace = SqlTrace::new();
        assert!(trace.records().is_empty());
        trace.scope(async { assert!(is_on()) }).await;
        assert!(!is_on());
    }

    #[tokio::test]
    async fn a_cached_read_is_a_miss_until_marked_a_hit() {
        let ((), records) = collect(async {
            let first = record_cached(CacheBranch::Ephemeral, &sample(), None);
            let second = record_cached(CacheBranch::Persistent, &sample(), None);
            mark_cache_hit(second);
            assert_eq!((first.0, second.0), (Some(0), Some(1)));
        })
        .await;
        let cache: Vec<_> = records.iter().map(|r| r.cache.unwrap()).collect();
        assert_eq!(
            cache,
            vec![
                CacheUse {
                    branch: CacheBranch::Ephemeral,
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

    fn limited(sql: &str, limit: i64) -> impl QueryFragment<Pg> {
        diesel::sql_query(sql.to_string()).bind::<BigInt, _>(limit)
    }

    #[tokio::test]
    async fn a_limited_read_is_cut_when_it_returns_as_many_rows_as_its_limit() {
        let unordered = "SELECT a FROM t WHERE b LIMIT $1";
        let ordered = "SELECT a FROM t WHERE b ORDER BY a LIMIT $1";
        let ((), records) = collect(async {
            note_rows(
                record_limited(
                    SqlPath::DirectLoad,
                    &limited(unordered, 3),
                    ReadLimit::rows(3),
                ),
                3,
            );
            note_rows(
                record_limited(
                    SqlPath::DirectLoad,
                    &limited(ordered, 3),
                    ReadLimit::rows(3),
                ),
                4,
            );
            note_rows(
                record_limited(
                    SqlPath::FetchMore,
                    &limited(unordered, 3),
                    ReadLimit::rows(3),
                ),
                2,
            );
            // Not run, or failed: nothing is known.
            let _ = record_limited(
                SqlPath::DirectLoad,
                &limited(unordered, 3),
                ReadLimit::rows(3),
            );
            // A read without a limit says nothing about cuts, whatever it
            // returned.
            record(SqlPath::DirectLoad, &limited(unordered, 3));
            let slot = record_cached(
                CacheBranch::Persistent,
                &limited(unordered, 2),
                Some(ReadLimit::rows(2)),
            );
            mark_cache_hit(slot);
            note_rows(slot, 2);
        })
        .await;
        let cuts: Vec<_> = records.iter().map(SqlRecord::cut).collect();
        assert_eq!(
            cuts,
            vec![
                Some(Cut::Unordered),
                Some(Cut::Ordered),
                None,
                None,
                None,
                Some(Cut::Unordered)
            ]
        );
        assert_eq!(
            records[0].limit,
            Some(TracedLimit {
                limit: ReadLimit::rows(3),
                ordered: false,
                rows: Some(3)
            })
        );
        assert_eq!(records[3].limit.unwrap().rows, None);
        assert_eq!(records[4].limit, None);
        assert_eq!(records[5].cache.unwrap().outcome, CacheOutcome::Hit);
    }

    fn ordered_at(sql: &str, binds: &[(&str, &str)], limit: i64) -> Option<bool> {
        let binds: Vec<SqlBind> = binds.iter().map(|(t, v)| bind(t, v)).collect();
        limit_is_ordered(sql, |at| binds.get(at)?.value.parse().ok(), limit)
    }

    #[test]
    fn the_order_that_counts_is_the_one_of_the_select_the_limit_closes() {
        // Its own ORDER BY.
        assert_eq!(
            ordered_at("SELECT a FROM t ORDER BY a LIMIT $1", &[("int8", "5")], 5),
            Some(true)
        );
        assert_eq!(ordered_at("SELECT a FROM t LIMIT 5", &[], 5), Some(false));
        // An ORDER BY of a subquery, a window or a quoted text is not it.
        assert_eq!(
            ordered_at(
                "SELECT a FROM (SELECT a FROM t ORDER BY a) s LIMIT $1",
                &[("int8", "5")],
                5
            ),
            Some(false)
        );
        assert_eq!(
            ordered_at(
                "SELECT row_number() OVER (PARTITION BY b ORDER BY a) FROM t LIMIT 5",
                &[],
                5
            ),
            Some(false)
        );
        assert_eq!(
            ordered_at("SELECT 'x ORDER BY a', \"ORDER BY\" FROM t LIMIT 5", &[], 5),
            Some(false)
        );
        // A bounded step with the same number is written first; the main
        // query, here an arm of the overflow union, is the last LIMIT.
        assert_eq!(
            ordered_at(
                "WITH w AS MATERIALIZED (SELECT a FROM t ORDER BY a LIMIT 11) \
                 (SELECT a FROM u WHERE a IN (SELECT a FROM w) LIMIT $1) \
                 UNION ALL (SELECT 0 WHERE (SELECT count(*) FROM w) > 10)",
                &[("int8", "11")],
                11
            ),
            Some(false)
        );
        // A page: the LIMIT in the middle, ordered in its own group; the
        // LATERAL after it has a LIMIT of another value.
        assert_eq!(
            ordered_at(
                "SELECT page.a FROM (SELECT a, b FROM t ORDER BY a, b LIMIT $1) page \
                 LEFT JOIN LATERAL (SELECT x FROM u ORDER BY x LIMIT 1) l ON true \
                 ORDER BY page.a",
                &[("int8", "4")],
                4
            ),
            Some(true)
        );
        // The ORDER BY of an earlier select of the same group does not order
        // a later one.
        assert_eq!(
            ordered_at(
                "SELECT a FROM t ORDER BY a UNION SELECT b FROM u LIMIT 5",
                &[],
                5
            ),
            Some(false)
        );
        // A limit the text does not have.
        assert_eq!(ordered_at("SELECT a FROM t LIMIT 5", &[], 6), None);
        assert_eq!(ordered_at("SELECT a FROM t", &[], 6), None);
        // Words that only contain the keyword are not it.
        assert_eq!(
            ordered_at("SELECT reorder_by, LIMITS FROM t LIMIT 2", &[], 2),
            Some(false)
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

    /// A STATEMENT SAYS HOW LONG IT TOOK: the time of the future sent
    /// through its slot, in microseconds; a slot timed twice (a cached
    /// read's lookup, then its load) sums the two; a statement never sent
    /// through its slot says nothing.
    #[tokio::test]
    async fn a_timed_statement_says_how_long_it_took() {
        let pause = |ms| async move { std::thread::sleep(std::time::Duration::from_millis(ms)) };
        let ((), records) = collect(async {
            let rows = record(SqlPath::DirectLoad, &sample())
                .time(async {
                    pause(20).await;
                    3
                })
                .await;
            assert_eq!(rows, 3);
            let cached = record_cached(CacheBranch::Plain, &sample(), None);
            assert_eq!(cached.time_call(|| 4), 4);
            cached.time(pause(10)).await;
            let limited = record_limited(
                SqlPath::FetchMore,
                &limited("SELECT a FROM t LIMIT $1", 1),
                ReadLimit::rows(1),
            );
            limited.time(pause(5)).await;
            note_rows(limited, 1);
            let _never_sent = record(SqlPath::DirectLoad, &sample());
        })
        .await;
        let took: Vec<Option<u64>> = records.iter().map(|r| r.took_us).collect();
        assert!(took[0].is_some_and(|us| us >= 20_000), "{took:?}");
        assert!(took[1].is_some_and(|us| us >= 10_000), "{took:?}");
        assert!(took[2].is_some_and(|us| us >= 5_000), "{took:?}");
        assert_eq!(took[3], None);
    }

    /// Two statements of one request in flight at once each say their own
    /// time, and the request is shorter than their sum.
    #[tokio::test]
    async fn joined_statements_are_timed_each_on_its_own() {
        let started = std::time::Instant::now();
        let ((), records) = collect(async {
            let one = record(SqlPath::DirectLoad, &sample());
            let two = record(SqlPath::DirectLoad, &sample());
            // A wait that leaves the task free to poll the other one.
            let wait = || {
                tokio::task::spawn_blocking(|| {
                    std::thread::sleep(std::time::Duration::from_millis(30))
                })
            };
            let _ = tokio::join!(one.time(wait()), two.time(wait()));
        })
        .await;
        let wall = started.elapsed().as_micros() as u64;
        let took: Vec<u64> = records.iter().map(|r| r.took_us.unwrap()).collect();
        assert!(took.iter().all(|us| *us >= 30_000), "{took:?}");
        assert!(wall < took.iter().sum::<u64>(), "{wall} {took:?}");
    }

    /// A STATEMENT SAYS WHO IT WAS ISSUED FOR.  Two futures joined in one
    /// task each record their own issuer, however their polls interleave;
    /// what is issued outside both says none.
    #[tokio::test]
    async fn a_record_carries_the_issuer_of_the_future_that_issued_it() {
        let one = diesel::sql_query("SELECT 1");
        let two = diesel::sql_query("SELECT 2");
        let read = |statement| Issuer {
            statement: Some(statement),
            step: Step::Read,
        };
        let ((), records) = collect(async {
            record(SqlPath::DirectLoad, &one);
            tokio::join!(
                issued_for(read(7), async {
                    tokio::task::yield_now().await;
                    record(SqlPath::DirectLoad, &one);
                    tokio::task::yield_now().await;
                    record(SqlPath::DirectLoad, &one);
                }),
                issued_for(read(9), async {
                    record(SqlPath::DirectLoad, &two);
                    tokio::task::yield_now().await;
                    record(SqlPath::DirectLoad, &two);
                }),
            );
            record(SqlPath::DirectLoad, &two);
        })
        .await;
        let said: Vec<(&str, Option<Issuer>)> =
            records.iter().map(|r| (r.sql.as_str(), r.issuer)).collect();
        assert_eq!(said.len(), 6);
        assert_eq!(said[0], ("SELECT 1", None));
        assert_eq!(said[5], ("SELECT 2", None));
        for (sql, issuer) in &said[1..5] {
            let want = if *sql == "SELECT 1" { 7 } else { 9 };
            assert_eq!(*issuer, Some(read(want)), "{said:?}");
        }
    }

    /// Off, `issued_for` installs nothing: the future runs as itself.
    #[tokio::test]
    async fn with_no_collector_an_issuer_is_not_installed() {
        let issuer = Issuer {
            statement: None,
            step: Step::Answer,
        };
        let seen = issued_for(issuer, async { current_issuer() }).await;
        assert_eq!(seen, None);
    }

    /// Under a collector already in scope, `collect_here` hands back what
    /// its future recorded, and the collector keeps it too.
    #[tokio::test]
    async fn collect_here_shares_the_collector_in_scope() {
        let one = diesel::sql_query("SELECT 1");
        let two = diesel::sql_query("SELECT 2");
        let outer = SqlTrace::new();
        let inner = outer
            .scope(async {
                record(SqlPath::DirectLoad, &one);
                collect_here(async { record(SqlPath::DirectLoad, &two) })
                    .await
                    .1
            })
            .await;
        assert_eq!(inner.len(), 1);
        assert_eq!(inner[0].sql, "SELECT 2");
        assert_eq!(outer.records().len(), 2);
        // With none in scope, a fresh one.
        let ((), alone) = collect_here(async {
            record(SqlPath::DirectLoad, &one);
        })
        .await;
        assert_eq!(alone.len(), 1);
        assert!(!is_on());
    }

    /// THE EXPLANATION'S OWN COLLECTOR RENDERS ONLY WHAT IT PRINTS.  With no
    /// collector in scope (the operator's trace log off), `collect_here`
    /// keeps the text, path and limit of each statement, and whether its
    /// `LIMIT` is ordered (read from the bind it names), but renders no bind
    /// and no `debug_query` text; under the trace log's collector it keeps
    /// everything that collector keeps, so the log writes what it wrote.
    #[tokio::test]
    async fn a_fresh_collect_here_renders_only_what_the_explanation_prints() {
        let read = diesel::sql_query("SELECT a FROM t WHERE a = ANY($1) ORDER BY a LIMIT $2")
            .bind::<Array<BigInt>, _>(vec![1i64, 2, 3])
            .bind::<BigInt, _>(3i64);
        let issue = || async {
            let slot = record_limited(SqlPath::DirectLoad, &read, ReadLimit::rows(3));
            note_rows(slot, 3);
        };
        let ((), explained) = collect_here(issue()).await;
        assert_eq!(explained.len(), 1);
        let r = &explained[0];
        assert_eq!(
            r.sql,
            "SELECT a FROM t WHERE a = ANY($1) ORDER BY a LIMIT $2"
        );
        assert_eq!(r.path, SqlPath::DirectLoad);
        assert_eq!(r.binds, Vec::<SqlBind>::new());
        assert_eq!(r.rendered, "");
        assert_eq!(r.cut(), Some(Cut::Ordered));

        let logged = SqlTrace::new();
        let ((), under_log) = logged.scope(collect_here(issue())).await;
        let full = &under_log[0];
        assert_eq!(
            full.binds,
            vec![bind("int8[]", "ARRAY[1,2,3]"), bind("int8", "3")]
        );
        assert!(
            full.rendered.ends_with("-- binds: [[1, 2, 3], 3]"),
            "{}",
            full.rendered
        );
        assert_eq!(full.cut(), Some(Cut::Ordered));
        assert_eq!(logged.records(), under_log);
        // `collect` (the golden files) keeps everything too.
        let ((), golden) = collect(issue()).await;
        assert_eq!(golden, under_log);
    }
}
