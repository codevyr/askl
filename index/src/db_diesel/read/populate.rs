//! One ephemeral layer's transaction: open or find the layer, insert
//! its symbols, instances and references, mark and commit.

use super::*;

/// WHERE A ROW THE ENGINE INSERTS SITS: in the innermost persistent declaration
/// whose TEXT holds it -- narrowest, then deepest in the tree, then earliest.
///
/// An extent is not always text.  The clang indexer has one extent to give a
/// declaration a macro generated: its invocation's.  When the invocation is
/// followed by a typed body,
///
/// ```c
/// #define PF(type, name, p) int blah; type blah_##name(int p)
/// PF(int, send, x) { return helper(x); }
/// ```
///
/// the function `blah_send` runs from the invocation through the body, the
/// invocation lies in its text, and `blah` -- whose extent is the invocation
/// -- lies in its bytes.  The indexer puts `blah` beside the function, where
/// the compiler read it.  So here bytes and tree disagree, and that is the one
/// thing this lookup can see about what a declaration is made of: A DECLARATION
/// WHOSE BYTES LIE IN A WIDER EXTENT THAT DOES NOT CONTAIN IT HAS NO TEXT OF
/// ITS OWN THERE, and a match passes it over.  `x` above is text of
/// `blah_send`.
///
/// "Does not contain it" is asked of the EXTENT, not of one instance: several
/// declarations can share an extent (a family one invocation generated, a file
/// compiled twice under two names), a tree gives what lies in them one parent,
/// and being inside any of them is agreement.
///
/// Without this the match sat in `blah`, outside the function it was typed in,
/// and `func("blah_send") { search("x") }` -- which reads the function's bytes
/// and so finds the text -- placed it in the sibling and reported nothing.
///
/// WHAT IT STILL CANNOT SEE.  The indexer's law is wider: a generated
/// declaration contains only what the compiler read inside it, whether or not
/// its bytes agree with the tree.  An instance row does not say it was
/// generated, so a match in `KHASH_INIT(x, int, my_hash)` at file level still
/// lands in one of the functions that invocation generated, where the indexer
/// would put a reference in the file.  That one is inside everything that
/// contains the invocation, so no scoped search loses it.
///
/// Expects the row as `t(object_id, start_off, end_off)` and yields
/// `own(nesting_level, dfs_enter)`, NULL when no declaration holds it.  One
/// index scan per row, as before: the candidates are the handful of extents
/// around the match, and the test is among those alone.
///
/// The `holds … c` test inside is containment, `fragments::contains("holds",
/// "c")`, spelled out because this is a `const` (its text is folded into
/// every layer cache key, see `layers.rs`); keep the two the same.
const PLACED_IN_LATERAL: &str = "\
    LEFT JOIN LATERAL ( \
        WITH around AS MATERIALIZED ( \
            SELECT si.nesting_level, si.dfs_enter, si.dfs_exit, si.offset_range \
            FROM index.symbol_instances si \
            WHERE si.object_id = t.object_id \
              AND si.layer > 0 \
              AND si.offset_range @> int4range(t.start_off, t.end_off) \
        ) \
        SELECT c.nesting_level, c.dfs_enter \
        FROM around c \
        WHERE NOT EXISTS ( \
            SELECT 1 FROM around wider \
            WHERE wider.offset_range @> c.offset_range \
              AND wider.offset_range <> c.offset_range \
              AND NOT EXISTS ( \
                  SELECT 1 FROM around holds \
                  WHERE holds.offset_range = wider.offset_range \
                    AND holds.dfs_enter < c.dfs_enter \
                    AND c.dfs_enter < holds.dfs_exit)) \
        ORDER BY upper(c.offset_range) - lower(c.offset_range) ASC, \
                 c.nesting_level DESC, c.dfs_enter ASC LIMIT 1 \
    ) own ON TRUE";

/// Spacing between consecutive DFS numbers, and therefore the room every
/// instance must leave between its own `dfs_enter` and `dfs_exit`.
///
/// This is free: each instance consumes a stride as it is numbered.  Query-time
/// rows are numbered into that gap (see `insert_instance_level`), so an instance
/// narrower than a stride cannot hold its own search matches — they land past
/// its `dfs_exit` and silently stop being its descendants, because containment
/// only ever reads the child's `dfs_enter`.
///
/// Stated as a producer law rather than as the ephemeral geometry's arithmetic:
/// the previous constant was `2 + 127 * 8 = 1018`, a derived number that read
/// like a bound and tied the upload contract to a runtime tuning choice.  The
/// upload validator enforces this one so a new indexer cannot quietly lose it.
pub const DFS_STRIDE: i64 = 1024;

// ============================================================================
// Ephemeral layer batch types
// ============================================================================

pub struct EphSymbolRow {
    pub name: String,
    pub path: String,
    pub project_id: i32,
    pub symbol_type: i32,
    pub scope: Option<i32>,
    pub leaf_name: String,
}

pub struct EphInstanceRow {
    pub symbol_id: i64,
    pub object_id: i32,
    pub start: i64,
    pub end: i64,
    pub instance_type: i32,
}

pub struct EphRefRow {
    pub to_symbol: i64,
    pub from_object: i32,
    pub start: i64,
    pub end: i64,
}

/// Narrow each i64 offset to i32 for the `int4range` column, failing loudly
/// on overflow rather than silently truncating.
fn try_offsets<I: Iterator<Item = i64>>(iter: I, kind: &'static str) -> Result<Vec<i32>> {
    iter.map(|off| {
        i32::try_from(off).map_err(|_| anyhow::anyhow!("{} offset {} exceeds i32 range", kind, off))
    })
    .collect()
}

/// Rewrite a Diesel error from a batch insert into a user-facing message when
/// it's a foreign-key violation.  The bare Diesel/Postgres message is
/// adequate for operators but useless to a query author who needs to know
/// *which input field* in their `ephemeral_*(...)` verb pointed at a
/// non-existent row.
///
/// `default_prefix` is used both as the fallback message prefix and (lower-
/// cased without "Failed to batch insert eph " noise) to label the verb that
/// triggered the insert.
fn explain_eph_insert_err(
    default_prefix: &'static str,
    err: diesel::result::Error,
) -> anyhow::Error {
    use diesel::result::{DatabaseErrorKind, Error as E};
    if let E::DatabaseError(DatabaseErrorKind::ForeignKeyViolation, info) = &err {
        let constraint = info.constraint_name().unwrap_or("");
        // Constraint names come in two generations: the historical ones
        // (Postgres RENAME preserves constraint names, so live DBs keep the
        // eph_layer-era names) and the ones a regenerated/squashed schema
        // would auto-derive from the current column names.  Match both so
        // the diagnostics survive a future baseline regeneration.
        let field = match constraint {
            "symbol_instances_symbol_fkey" => Some(("ephemeral_instance", "symbol_id")),
            "symbol_instances_object_id_fkey" => Some(("ephemeral_instance", "object_id")),
            "symbol_instances_eph_layer_fkey" | "symbol_instances_layer_fkey" => {
                Some(("ephemeral_instance", "layer"))
            }
            "symbol_refs_to_symbol_fkey" => Some(("ephemeral_ref", "to_symbol")),
            "symbol_refs_eph_layer_fkey" | "symbol_refs_layer_fkey" => {
                Some(("ephemeral_ref", "layer"))
            }
            "symbols_eph_layer_fkey" | "symbols_layer_fkey" => Some(("ephemeral_symbol", "layer")),
            _ => None,
        };
        if let Some((verb, fname)) = field {
            return anyhow::anyhow!(
                "{}: '{}' refers to a row that does not exist \
                 (or is in a different layer than this insert can see). \
                 Postgres constraint: {}",
                verb,
                fname,
                constraint
            );
        }
    }
    anyhow::anyhow!("{}: {}", default_prefix, err)
}

/// Batch of ephemeral rows to insert into a single layer.
pub struct LayerBatch {
    pub symbols: Vec<EphSymbolRow>,
    pub instances: Vec<EphInstanceRow>,
    pub refs: Vec<EphRefRow>,
}

impl LayerBatch {
    pub fn new() -> Self {
        Self {
            symbols: Vec::new(),
            instances: Vec::new(),
            refs: Vec::new(),
        }
    }
}

impl Index {
    // ========================================================================
    // Ephemeral layer CRUD
    // ========================================================================

    /// Begin a transactional ephemeral layer create-or-find.
    ///
    /// Opens a database transaction and performs an atomic upsert on `layers`.
    /// Returns an `EphTransaction` that holds the connection with an open transaction.
    /// Most callers should use [`Index::with_eph_layer`] instead, which owns
    /// commit/rollback and the 2-phase `populated` flip through a scoped closure.
    ///
    /// The `created` flag uses PostgreSQL's `xmax = 0` trick: a freshly inserted row
    /// has xmax=0, while an ON CONFLICT UPDATE sets xmax to the updating transaction.
    ///
    /// ## Implicit serialization between concurrent creators
    ///
    /// Two requests with the same `hash` that race for the layer will both
    /// reach the `INSERT … ON CONFLICT` statement; the loser blocks on a
    /// row-level lock until the winner's transaction commits or rolls back.
    /// The winner inserts with `populated = FALSE`, runs the populate batch,
    /// flips `populated = TRUE`, and commits — all in one transaction.  The
    /// loser unblocks after the commit and sees `created = false, populated
    /// = true`.  A `created = false, populated = false` cache hit is an
    /// anomaly (someone committed the layer row without running the populate
    /// batch — e.g. a future writer that bypasses [`Index::with_eph_layer`]);
    /// it surfaces as an error rather than a silently-half-built layer.
    ///
    /// ## `parent_id` semantics under cache collision
    ///
    /// `parent_id` is recorded only when the row is *first* inserted; the
    /// `ON CONFLICT DO UPDATE` clause only touches `last_used`.  Under
    /// per-root materialisation this is vacuous rather than a caveat: a
    /// layer's parent is a pure function of its hash (a root shard's hash
    /// folds its root's identity and its parent IS that root; a selection
    /// shard's hash folds its parent id), so a cache hit always carries the
    /// same `parent_id` the caller would have written.
    pub async fn create_eph_layer(
        &self,
        parent_id: Option<i64>,
        root_shard_id: Option<i64>,
        hash: &[u8],
        kind: EphLayerKind,
    ) -> Result<EphTransaction<'_>> {
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let query = diesel::sql_query("BEGIN");
        super::sql_trace::record(SqlPath::LayerPopulate, &query)
            .time(query.execute(&mut *conn))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to BEGIN transaction: {}", e))?;

        // Diesel-DSL upsert: VALUES + ON CONFLICT (hash) DO UPDATE SET
        // last_used = now() RETURNING (id, xmax = 0 AS created, populated, truncated).
        // The `xmax = 0` projection is PG-specific (works because a
        // freshly-inserted row has xmax = 0 while an ON CONFLICT DO
        // UPDATE bumps xmax to the updating txid) — express it via a
        // `sql::<Bool>` fragment.
        //
        // `truncated` is reset to FALSE on insert (a fresh layer has not
        // truncated anything yet); on cache hit we read the value previously
        // written by the layer's original creator so the caller can re-emit
        // the same warning.
        use crate::schema_diesel::layers;
        use diesel::sql_types::Bool;
        let query = diesel::insert_into(layers::table)
            .values((
                layers::parent_id.eq(parent_id),
                layers::root_shard_id.eq(root_shard_id),
                layers::hash.eq(hash),
                layers::kind.eq(kind.as_str()),
                layers::populated.eq(false),
                layers::truncated.eq(false),
            ))
            .on_conflict(layers::hash)
            .do_update()
            .set(layers::last_used.eq(diesel::dsl::now))
            .returning((
                layers::id,
                diesel::dsl::sql::<Bool>("xmax = 0"),
                layers::populated,
                layers::truncated,
            ));
        let upsert_result = super::sql_trace::record(SqlPath::LayerPopulate, &query)
            .time(query.get_result::<(i64, bool, bool, bool)>(&mut *conn))
            .await;
        let (id, created, populated, truncated_on_open) = match upsert_result {
            Ok(row) => row,
            Err(e) => {
                let query = diesel::sql_query("ROLLBACK");
                let _ = super::sql_trace::record(SqlPath::LayerPopulate, &query)
                    .time(query.execute(&mut *conn))
                    .await;
                // A parent/root-shard FK violation here means the referenced
                // layer was purged between this statement's earlier
                // materialization steps and this insert (e.g. `purge_eph_cache`
                // won the layers lock in the gap between a root shard's commit
                // and its selection shard).  The cache is coherent — this
                // request just
                // straddled the purge — so tell the user to retry rather
                // than surfacing a raw constraint error.
                use diesel::result::{DatabaseErrorKind, Error as E};
                if let E::DatabaseError(DatabaseErrorKind::ForeignKeyViolation, info) = &e {
                    let constraint = info.constraint_name().unwrap_or("");
                    // Both constraint-name generations: historical
                    // (eph_layers_*, preserved by RENAME on live DBs) and
                    // regenerated-baseline (layers_*).
                    if constraint.starts_with("eph_layers_") || constraint.starts_with("layers_") {
                        anyhow::bail!(
                            "ephemeral cache was purged while this statement was \
                             executing (index update or project deletion); \
                             please retry the query"
                        );
                    }
                }
                return Err(anyhow::anyhow!("Failed to upsert eph layer: {}", e));
            }
        };

        // 2-PC sanity check: cache hits must be populated.  A
        // `created=false, populated=false` row means a previous writer
        // committed the layer without running the populate batch — an
        // invariant violation we'd rather see than silently feed callers
        // half-built state.
        if !created && !populated {
            let query = diesel::sql_query("ROLLBACK");
            let _ = super::sql_trace::record(SqlPath::LayerPopulate, &query)
                .time(query.execute(&mut *conn))
                .await;
            anyhow::bail!(
                "layers row id={} found with populated=false on cache hit; \
                 a previous writer committed without running the populate batch \
                 (this would silently return wrong results — see Index::with_eph_layer)",
                id,
            );
        }

        Ok(EphTransaction {
            conn,
            layer_id: id,
            created,
            truncated_on_open,
            finished: false,
        })
    }

    /// Run `body` inside an ephemeral-layer transaction, committing on success
    /// and rolling back on error.  This is the safe entry point: the
    /// `EphTransaction` cannot escape the closure, so a future cancellation
    /// or `?` early-return cannot leave a dangling open transaction.
    ///
    /// Returns `(layer_id, created, body_result)`.
    ///
    /// ## Implicit serialization between concurrent creators
    ///
    /// The contract documented on [`Index::create_eph_layer`] applies: the
    /// loser of a hash race blocks on the row lock until the winner
    /// commits, so populating-and-committing inside `body` is what keeps
    /// concurrent readers from seeing an empty layer.
    ///
    /// ## Cancellation
    ///
    /// If the outer future returned by `with_eph_layer` is dropped before
    /// either branch of the match resolves, the open transaction goes back
    /// into the bb8 pool with `EphTransaction.finished = false`.
    /// [`EphTransaction::Drop`] is synchronous and only logs at error level
    /// — it does **not** issue `ROLLBACK`. Cleanup happens at the *next*
    /// checkout of that connection via
    /// `RecyclingMethod::CustomQuery("ROLLBACK")` (configured in
    /// [`Index::connect`]).  In other words, the cancellation safety of
    /// this API depends on the pool recycling configuration; do not change
    /// `RecyclingMethod` without revisiting this contract.
    pub async fn with_eph_layer<'s, F>(
        &'s self,
        parent_id: Option<i64>,
        root_shard_id: Option<i64>,
        hash: &[u8],
        kind: EphLayerKind,
        body: F,
    ) -> Result<LayerOutcome>
    where
        F: for<'b> FnOnce(&'b mut EphTransaction<'s>) -> EphScopedFut<'b, bool>,
    {
        let mut txn = self
            .create_eph_layer(parent_id, root_shard_id, hash, kind)
            .await?;
        let layer_id = txn.layer_id();
        let created = txn.created();

        // Cache hit: skip the populate callback entirely and propagate the
        // `truncated` flag that the original creator already wrote.  Doing
        // this here (rather than expecting every caller to check `created`)
        // keeps the body closure single-shape and ensures cached truncation
        // warnings always surface to the caller.
        if !created {
            let truncated = txn.truncated_on_open();
            txn.commit().await?;
            return Ok(LayerOutcome {
                layer_id,
                created: false,
                truncated,
            });
        }

        match super::sql_trace::in_layer_populate(body(&mut txn)).await {
            Ok(truncated) => {
                // 2-PC: record `truncated` and `populated` in the same
                // transaction as the populate batch so the flag and the rows
                // commit atomically.
                txn.mark_truncated(truncated).await?;
                txn.mark_populated().await?;
                txn.commit().await?;
                Ok(LayerOutcome {
                    layer_id,
                    created: true,
                    truncated,
                })
            }
            Err(e) => {
                let _ = txn.rollback().await;
                Err(e)
            }
        }
    }
}

/// Helper for `RETURNING id` on BigInt columns.
#[derive(diesel::QueryableByName)]
struct IdRow {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    id: i64,
}

/// Holds a pooled connection with an open transaction for atomic ephemeral layer
/// create+populate. Created by `Index::create_eph_layer`.
///
/// The caller must call `commit()` or `rollback()`. If dropped without either
/// (e.g. early `?` return), the pool's `RecyclingMethod::CustomQuery("ROLLBACK")`
/// cleans up the stale transaction on next checkout.
pub struct EphTransaction<'a> {
    conn: bb8::PooledConnection<'a, AsyncPgConnection>,
    layer_id: i64,
    created: bool,
    /// Value of `layers.truncated` as observed when the layer was opened.
    /// On a cache hit this is what the layer's original creator wrote.  On a
    /// cache miss it is the freshly-inserted default (false); the populate
    /// callback may flip it via [`mark_truncated`].
    truncated_on_open: bool,
    finished: bool,
}

impl<'a> EphTransaction<'a> {
    pub fn layer_id(&self) -> i64 {
        self.layer_id
    }

    /// The transaction's own connection, for populate closures that defer
    /// their (read-only) queries into the cache-miss path — e.g.
    /// [`Index::search_content_matches_on`].  The connection is inside the
    /// open layer transaction; callers must not issue transaction-control
    /// statements on it.
    pub fn connection(&mut self) -> &mut AsyncPgConnection {
        &mut *self.conn
    }

    pub fn created(&self) -> bool {
        self.created
    }

    /// Whether this layer was already marked truncated when opened.  Used by
    /// [`Index::with_eph_layer`] to return the right `truncated` value on a
    /// cache hit (when the populate callback does not run).
    pub fn truncated_on_open(&self) -> bool {
        self.truncated_on_open
    }

    /// Insert a batch of rows into this layer, scoped to one project: rows
    /// whose object (or explicit `project_id`, for symbols) does not belong
    /// to `project_id` are filtered out by the SQL itself — a per-root layer
    /// contains exactly one project's rows, and the partitioning lives in
    /// the insert statements, never in Rust.  Note the resulting
    /// micro-semantic: an instance/ref naming an object outside the project
    /// is silently dropped by the JOIN rather than raising an FK error
    /// (only reachable via hand-written `layer {}` ops; these inserts are
    /// already non-exact via ON CONFLICT DO NOTHING).
    /// Returns the IDs of inserted symbols (in insertion order).
    pub async fn insert_batch(&mut self, batch: &LayerBatch, project_id: i32) -> Result<Vec<i64>> {
        let symbol_ids = self
            .insert_symbols_scoped(&batch.symbols, project_id)
            .await?;
        self.insert_instances_scoped(&batch.instances, project_id)
            .await?;
        self.insert_refs_scoped(&batch.refs, project_id).await?;
        Ok(symbol_ids)
    }

    async fn insert_symbols_scoped(
        &mut self,
        rows: &[EphSymbolRow],
        project_id: i32,
    ) -> Result<Vec<i64>> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        use diesel::sql_types::{Array, BigInt, Integer, Nullable, Text};

        let layer_id = self.layer_id;
        let conn = &mut *self.conn;

        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        let paths: Vec<&str> = rows.iter().map(|r| r.path.as_str()).collect();
        let project_ids: Vec<i32> = rows.iter().map(|r| r.project_id).collect();
        let symbol_types: Vec<i32> = rows.iter().map(|r| r.symbol_type).collect();
        let scopes: Vec<Option<i32>> = rows.iter().map(|r| r.scope).collect();
        let leaf_names: Vec<&str> = rows.iter().map(|r| r.leaf_name.as_str()).collect();

        let query = diesel::sql_query(
            "INSERT INTO index.symbols (id, name, symbol_path, project_id, symbol_type, symbol_scope, leaf_name, layer) \
             SELECT nextval('index.eph_symbol_id_seq'), \
                    t.name, t.path::ltree, t.project_id, t.symbol_type, t.scope, t.leaf_name, $7 \
             FROM UNNEST($1::text[], $2::text[], $3::int4[], $4::int4[], $5::int4[], $6::text[]) \
             AS t(name, path, project_id, symbol_type, scope, leaf_name) \
             WHERE t.project_id = $8 \
             RETURNING id"
        )
            .bind::<Array<Text>, _>(&names)
            .bind::<Array<Text>, _>(&paths)
            .bind::<Array<Integer>, _>(&project_ids)
            .bind::<Array<Integer>, _>(&symbol_types)
            .bind::<Array<Nullable<Integer>>, _>(&scopes)
            .bind::<Array<Text>, _>(&leaf_names)
            .bind::<BigInt, _>(layer_id)
            .bind::<Integer, _>(project_id);
        let inserted: Vec<IdRow> = super::sql_trace::record(SqlPath::LayerPopulate, &query)
            .time(query.get_results(conn))
            .await
            .map_err(|e| explain_eph_insert_err("Failed to batch insert eph symbols", e))?;

        Ok(inserted.into_iter().map(|r| r.id).collect())
    }

    async fn insert_instances_scoped(
        &mut self,
        rows: &[EphInstanceRow],
        project_id: i32,
    ) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let layer_id = self.layer_id;

        // One statement for the whole batch.  An ephemeral instance is placed
        // inside the innermost PERSISTENT instance containing it, so no row in
        // the batch depends on another row in the batch and the insert order
        // carries no meaning.
        //
        // This used to run outermost-first, one statement per level of nesting
        // within the batch, so a `search("a") { search("b") }` inner match
        // could be numbered inside the outer one.  That premise was wrong in
        // two ways.  The two searches materialise into SEPARATE layers, so
        // they were never in one batch to begin with; and letting one layer's
        // row site another layer's row makes a CACHED layer's numbering depend
        // on whichever query happened to populate it first.  Placement has to
        // be a function of persistent data alone, which is what `si.layer > 0`
        // in the owner lookup now enforces.
        let refs: Vec<&EphInstanceRow> = rows.iter().collect();
        self.insert_instance_level(&refs, project_id, layer_id)
            .await
    }

    async fn insert_instance_level(
        &mut self,
        rows: &[&EphInstanceRow],
        project_id: i32,
        layer_id: i64,
    ) -> Result<()> {
        use diesel::sql_types::{Array, BigInt, Integer};
        let conn = &mut *self.conn;

        let sym_ids: Vec<i64> = rows.iter().map(|r| r.symbol_id).collect();
        let object_ids: Vec<i32> = rows.iter().map(|r| r.object_id).collect();
        let starts: Vec<i32> = try_offsets(rows.iter().map(|r| r.start), "start")?;
        let ends: Vec<i32> = try_offsets(rows.iter().map(|r| r.end), "end")?;
        let instance_types: Vec<i32> = rows.iter().map(|r| r.instance_type).collect();

        let query = diesel::sql_query(
            // An ephemeral instance has to take a place in the object's DFS
            // order, or it falls outside every interval and the engine cannot
            // see it at all.  This is what the sparse stride is for: slot it
            // just inside its owner -- the innermost persistent instance whose
            // extent contains it -- without renumbering anything.
            //
            // Offsets start at +2 because +1 is where a ref of the same owner
            // sits, and an instance placed there would swallow the owner's own
            // references.  The whole batch must fit in the gap between the
            // owner and its first real child, which is one stride wide.
            //
            // The slot ordinal is therefore taken PER OWNER, not per batch.
            // `WITH ORDINALITY` numbers 1..N across the entire UNNEST, so a
            // fixed-width slot keyed on it overflows once the batch -- not the
            // owner -- exceeds the stride: 200 matches in 200 DIFFERENT files
            // was enough, and the late ones landed inside whichever real
            // declaration happened to occupy that number.  Nothing detects it;
            // the row simply reports as a descendant of a symbol it has no
            // relation to.
            //
            // So partition by owner and clamp to what the gap holds:
            //
            //     slot  = min(row_number within owner, 1022)
            //     enter = base + 1 + slot
            //     exit  = base + 2 + slot
            //
            // AN EPHEMERAL INSTANCE IS A LEAF -- width 1, containing nothing.
            // That is not a new limitation, it is already the case: a ref sits
            // at `base + 1`, below every slot, and the `si.layer > 0` owner
            // rule stops an ephemeral row owning another.
            // `references.rs` requires `sr.dfs_enter < from_inst.dfs_exit`,
            // which the old 8-wide slot already failed for its own refs.  So
            // those 7 interior numbers were dead space.
            //
            // Making them leaves buys three things.  Capacity goes 127 -> 1022
            // per owner, above DEFAULT_READ_CAP, so the clamp is unreachable in
            // practice rather than a documented caveat.  `dfs_enter` stays
            // unique per object for ephemeral rows too.  And LAMINARITY BECOMES
            // AUTOMATIC: width-1 integer intervals cannot partially overlap,
            // whatever picks the ordinal, so two rows under one owner from
            // different batches are always siblings -- a property the old fixed
            // grid provided only by construction, and which a batch-sized slot
            // width destroyed when that was tried.
            //
            // Slot 1022 ends at `base + 1024`, exactly where the owner's first
            // real child begins; strict containment excludes it, so nothing real
            // is ever swallowed.  That also makes DFS_STRIDE the exact width an
            // owner needs, rather than a derived 1018.
            //
            // PAST 1022 ROWS the slots repeat, and what that means changed when
            // the DFS position became an instance's identity: colliding rows
            // used to coexist as siblings with equal intervals, and now the
            // second one hits `symbol_instances_layer_uq (object_id, dfs_enter,
            // layer)` and is DROPPED by the `ON CONFLICT DO NOTHING` below.
            // Unreachable through `search()` and `loc()`, whose match sets are
            // bounded by DEFAULT_READ_CAP = 1000 < 1022 in a single statement,
            // and each populate issues exactly one instance insert.  Reachable
            // only from a hand-written `layer { … }` op naming more than 1022
            // instances under one owner, which would silently lose the excess.
            //
            // The same change removed the dedup this statement used to get for
            // free: the old index was (symbol, object_id, offset_range, layer),
            // so two identical instance rows in one batch collapsed to one.
            // They no longer do -- they take different slots.  No caller
            // produces them (a content scan yields distinct ranges; `loc()`
            // gives every match its own symbol), so this is a `layer { … }`
            // nicety that was never a stated rule.
            //
            // Nesting ephemeral rows is NOT what the spare width was for.  It
            // needs sequenced materialisation -- an inner search scoped to an
            // outer one, so the byte ranges genuinely nest and the layer chain
            // keeps placement deterministic.  Inventing an order here would
            // claim containment the bytes do not support.
            //
            // WHERE A MATCH SITS is `PLACED_IN_LATERAL`, shared with
            // `insert_refs_scoped`.
            //
            // FOLDING PLAYS NO PART.  There used to be an exclusion here,
            // `NOT si.folded`, on the argument that a macro's expansion "owns
            // no text": every byte of `CHECK(sizeof(struct x))` was typed by
            // the caller, so a match there had to be the calling function's.
            // It still is.  The declaration `CHECK` generates lies inside the
            // function's interval, so a match placed in it is inside the
            // function too, and `func("f") { search("x") }` finds it by the
            // interval alone.  Whether the generated declaration is LISTED is
            // its symbol's `folded`, read by the traversal filter and by
            // nothing here.
            format!(
            "INSERT INTO index.symbol_instances \
                 (id, symbol, object_id, offset_range, instance_type, layer, \
                  nesting_level, dfs_enter, dfs_exit) \
             SELECT nextval('index.eph_instance_id_seq'), \
                    s.symbol_id, s.object_id, int4range(s.start_off, s.end_off), s.instance_type, $6, \
                    s.own_level + 1, \
                    s.base + 1 + s.slot, \
                    s.base + 2 + s.slot \
             FROM ( \
                 SELECT t.symbol_id, t.object_id, t.start_off, t.end_off, t.instance_type, \
                        COALESCE(own.nesting_level, 0) AS own_level, \
                        COALESCE(own.dfs_enter, 0)     AS base, \
                        LEAST(ROW_NUMBER() OVER w, 1022) AS slot \
                 FROM UNNEST($1::int8[], $2::int4[], $3::int4[], $4::int4[], $5::int4[]) \
                 WITH ORDINALITY \
                 AS t(symbol_id, object_id, start_off, end_off, instance_type, ord) \
                 JOIN index.objects o ON o.id = t.object_id AND o.project_id = $7 \
                 {PLACED_IN_LATERAL} \
                 WINDOW w AS (PARTITION BY t.object_id, COALESCE(own.dfs_enter, 0) \
                              ORDER BY t.start_off, t.end_off, t.ord) \
             ) s \
             ON CONFLICT DO NOTHING"
        ))
            .bind::<Array<BigInt>,  _>(&sym_ids)
            .bind::<Array<Integer>, _>(&object_ids)
            .bind::<Array<Integer>, _>(&starts)
            .bind::<Array<Integer>, _>(&ends)
            .bind::<Array<Integer>, _>(&instance_types)
            .bind::<BigInt, _>(layer_id)
            .bind::<Integer, _>(project_id);
        super::sql_trace::record(SqlPath::LayerPopulate, &query)
            .time(query.execute(conn))
            .await
            .map_err(|e| explain_eph_insert_err("Failed to batch insert eph instances", e))?;
        Ok(())
    }

    async fn insert_refs_scoped(&mut self, rows: &[EphRefRow], project_id: i32) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        use diesel::sql_types::{Array, BigInt, Integer};

        let layer_id = self.layer_id;
        let conn = &mut *self.conn;

        let to_symbols: Vec<i64> = rows.iter().map(|r| r.to_symbol).collect();
        let from_objects: Vec<i32> = rows.iter().map(|r| r.from_object).collect();
        let starts: Vec<i32> = try_offsets(rows.iter().map(|r| r.start), "start")?;
        let ends: Vec<i32> = try_offsets(rows.iter().map(|r| r.end), "end")?;

        let query = diesel::sql_query(
            // Same placement as ephemeral instances, except a ref is a point:
            // it sits one step inside the instance it is placed in rather
            // than taking an interval.  `PLACED_IN_LATERAL` is the rule.
            format!(
                "INSERT INTO index.symbol_refs \
                 (id, to_symbol, from_object, from_offset_range, layer, \
                  nesting_level, dfs_enter) \
             SELECT nextval('index.eph_ref_id_seq'), \
                    t.to_symbol, t.object_id, int4range(t.start_off, t.end_off), $5, \
                    COALESCE(own.nesting_level, 0) + 1, \
                    COALESCE(own.dfs_enter, 0) + 1 \
             FROM UNNEST($1::int8[], $2::int4[], $3::int4[], $4::int4[]) \
             AS t(to_symbol, object_id, start_off, end_off) \
             JOIN index.objects o ON o.id = t.object_id AND o.project_id = $6 \
             {PLACED_IN_LATERAL} \
             ON CONFLICT DO NOTHING"
            ),
        )
        .bind::<Array<BigInt>, _>(&to_symbols)
        .bind::<Array<Integer>, _>(&from_objects)
        .bind::<Array<Integer>, _>(&starts)
        .bind::<Array<Integer>, _>(&ends)
        .bind::<BigInt, _>(layer_id)
        .bind::<Integer, _>(project_id);
        super::sql_trace::record(SqlPath::LayerPopulate, &query)
            .time(query.execute(conn))
            .await
            .map_err(|e| explain_eph_insert_err("Failed to batch insert eph refs", e))?;
        Ok(())
    }

    /// Flip the 2-PC `populated` flag for this layer to `TRUE`.  Called by
    /// [`Index::with_eph_layer`] just before COMMIT once the populate batch
    /// has succeeded.  Must run inside the same transaction as the populate
    /// inserts so the flag and the rows commit atomically.
    pub async fn mark_populated(&mut self) -> Result<()> {
        use crate::schema_diesel::layers;
        let query = diesel::update(layers::table.filter(layers::id.eq(self.layer_id)))
            .set(layers::populated.eq(true));
        super::sql_trace::record(SqlPath::LayerPopulate, &query)
            .time(query.execute(&mut *self.conn))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to mark eph layer populated: {}", e))?;
        Ok(())
    }

    /// Record whether the populate batch was truncated by a result cap.  Called
    /// by [`Index::with_eph_layer`] just before COMMIT on a freshly-inserted
    /// layer (cache miss).  Cache hits do NOT call this — they inherit the
    /// value already on the row (see `truncated_on_open`).
    pub async fn mark_truncated(&mut self, truncated: bool) -> Result<()> {
        use crate::schema_diesel::layers;
        let query = diesel::update(layers::table.filter(layers::id.eq(self.layer_id)))
            .set(layers::truncated.eq(truncated));
        super::sql_trace::record(SqlPath::LayerPopulate, &query)
            .time(query.execute(&mut *self.conn))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to mark eph layer truncated: {}", e))?;
        Ok(())
    }

    /// COMMIT the transaction. Consumes self, returns the connection to the pool.
    pub async fn commit(mut self) -> Result<()> {
        let query = diesel::sql_query("COMMIT");
        super::sql_trace::record(SqlPath::LayerPopulate, &query)
            .time(query.execute(&mut *self.conn))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to COMMIT eph transaction: {}", e))?;
        self.finished = true;
        Ok(())
    }

    /// ROLLBACK the transaction. Consumes self.
    pub async fn rollback(mut self) -> Result<()> {
        let query = diesel::sql_query("ROLLBACK");
        let _ = super::sql_trace::record(SqlPath::LayerPopulate, &query)
            .time(query.execute(&mut *self.conn))
            .await;
        self.finished = true;
        Ok(())
    }
}

impl Drop for EphTransaction<'_> {
    fn drop(&mut self) {
        if !self.finished {
            // Cannot issue async ROLLBACK from Drop. The pool's
            // RecyclingMethod::CustomQuery("ROLLBACK") will clean up the stale
            // transaction when this connection is next checked out.
            tracing::error!(
                layer_id = self.layer_id,
                "EphTransaction dropped without commit/rollback — \
                 pool will ROLLBACK on next checkout"
            );
        }
    }
}
