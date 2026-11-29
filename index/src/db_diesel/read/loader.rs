//! The SQL result cache's funnel: every cached read of the index goes
//! through these loads.

use super::*;

impl Index {
    /// Execute a read query through the SQL result cache — the single entry
    /// point ("proxy") for cacheable reads.  The key is derived from the
    /// query's rendered SQL + binds, so any query routed through here is
    /// keyed on exactly what Postgres would see; a future query cannot be
    /// under-keyed by forgetting a parameter.
    ///
    /// Order matters: a cache hit never touches the connection pool; the
    /// cache epoch is snapshotted BEFORE the DB read so a concurrent
    /// [`SqlResultCache::clear`] (index mutation committing) rejects this
    /// load's insert.  A query that fails to render degrades to a plain
    /// uncached load through the same path.
    ///
    /// NOT for populate closures: those run inside an [`EphTransaction`] on
    /// `txn.connection()` and must see uncommitted state — keeping them off
    /// `Index` methods is the structural opt-out.
    pub async fn cached_load<Q, T>(&self, query: Q) -> Result<std::sync::Arc<Vec<T>>>
    where
        Q: diesel_async::methods::LoadQuery<'static, AsyncPgConnection, T>
            + diesel::query_builder::QueryFragment<Pg>
            + 'static,
        T: Clone + Send + Sync + super::sql_cache::CacheWeight + 'static,
    {
        self.cached_load_as(CacheBranch::Plain, None, query).await
    }

    /// [`Index::cached_load`] for a read that can be cut: `limit` is the
    /// `LIMIT` the caller applied and compares the rows with.  It goes to the
    /// SQL trace and nowhere else (see `sql_trace::TracedLimit`).
    pub async fn cached_load_limited<Q, T>(
        &self,
        limit: ReadLimit,
        query: Q,
    ) -> Result<std::sync::Arc<Vec<T>>>
    where
        Q: diesel_async::methods::LoadQuery<'static, AsyncPgConnection, T>
            + diesel::query_builder::QueryFragment<Pg>
            + 'static,
        T: Clone + Send + Sync + super::sql_cache::CacheWeight + 'static,
    {
        self.cached_load_as(CacheBranch::Plain, Some(limit), query)
            .await
    }

    /// [`Index::cached_load`], told which instantiation of a partitioned
    /// read the query is, and the limit of a read that can be cut.  Both go
    /// to the SQL trace and nowhere else.
    async fn cached_load_as<Q, T>(
        &self,
        branch: CacheBranch,
        limit: Option<ReadLimit>,
        query: Q,
    ) -> Result<std::sync::Arc<Vec<T>>>
    where
        Q: diesel_async::methods::LoadQuery<'static, AsyncPgConnection, T>
            + diesel::query_builder::QueryFragment<Pg>
            + 'static,
        T: Clone + Send + Sync + super::sql_cache::CacheWeight + 'static,
    {
        use super::sql_cache::{vec_weight, CacheKey};

        // Before the lookup: a hit is traced like a miss.
        let traced = super::sql_trace::record_cached(branch, &query, limit);
        let key = CacheKey::for_query::<T, _>(&query);
        if let Some(k) = &key {
            if let Some(hit) = self.sql_cache.get::<T>(k) {
                super::sql_trace::mark_cache_hit(traced);
                super::sql_trace::note_cached_rows(traced, hit.len());
                return Ok(hit);
            }
        }

        let epoch = self.sql_cache.epoch();
        let mut connection = self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;
        let rows: Vec<T> = query
            .load(&mut *connection)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to load cached query: {}", e))?;
        drop(connection);
        super::sql_trace::note_cached_rows(traced, rows.len());

        let arc = std::sync::Arc::new(rows);
        if let Some(k) = key {
            let bytes = vec_weight(&arc);
            self.sql_cache.put_if_epoch(k, arc.clone(), bytes, epoch);
        }
        Ok(arc)
    }

    /// The ONLY way to run an eph-visible read on the query hot path.
    ///
    /// Instantiates the query template `build` per branch via the
    /// [`EphVisibility`] capability token:
    ///
    /// - `chain_dependent = false`: a PERSISTENT instantiation (root-only:
    ///   every eph column `= ANY($roots)` — its cache key carries the
    ///   root-id binds, deliberately root-scoped, but stays chain-free, so
    ///   the expensive branch is shared across all upstream ephemeral
    ///   contexts under the same visible root set) plus an EPH
    ///   instantiation (roots ∪ chain visibility + the sign-form
    ///   disjointness guard, chain-keyed).  Results merge with mandatory
    ///   row-identity dedup: node consumers are duplicate-sensitive, so
    ///   dedup is a correctness requirement, which also makes a missing
    ///   guard benign (wasted cache bytes, never wrong results).
    /// - `chain_dependent = true` (the read's traversal consults the chain
    ///   in a subquery, [`crate::db_diesel::Traversal::is_chain_dependent`]): the
    ///   partition union would not equal the legacy result, so ONE Combined
    ///   legacy-visibility query runs instead — still cached, chain-keyed.
    ///
    /// The builder cannot skip the split or leak the chain: tokens are only
    /// minted here, and the chain ids live inside the token.
    ///
    /// ## Accepted limitations (documented, by design decision)
    ///
    /// - **Torn reads under concurrent mutation**: the two branch loads
    ///   are separate statements (and independent cache states); a
    ///   mutation committing between them can merge pre- and
    ///   post-mutation rows in one result.  Legacy already had this
    ///   window BETWEEN query families (READ COMMITTED, one statement
    ///   each); the intra-family window is new and accepted for a
    ///   single-user tool — the epoch check prevents such reads from
    ///   being cached, not from being returned once.
    /// - **Sharing scope**: the persistent branch's key contains ALL
    ///   binds.  Statements whose inputs embed chain-derived ids
    ///   (negative instance ids from an upstream eph selection) therefore
    ///   do not share across chains — cross-chain sharing applies to
    ///   selections whose inputs are chain-free (typically the first
    ///   statement of a pipeline).
    /// - **Combined fallback**: direct/innermost/outer-parent filters are
    ///   chain-dependent and demote to one Combined query.  With an empty
    ///   chain those keys are still stable and shared; only cross-chain
    ///   sharing for eph workloads is lost.  Partitioning those
    ///   subqueries is a possible follow-up.
    pub async fn cached_load_partitioned<Q, T, F>(
        &self,
        eph: &EphContext,
        chain_dependent: bool,
        limit: Option<ReadLimit>,
        build: F,
    ) -> Result<Vec<T>>
    where
        F: Fn(&EphVisibility) -> Q,
        Q: diesel_async::methods::LoadQuery<'static, AsyncPgConnection, T>
            + diesel::query_builder::QueryFragment<Pg>
            + 'static,
        T: Clone + Send + Sync + super::sql_cache::CacheWeight + super::sql_cache::RowKey + 'static,
    {
        if chain_dependent {
            let vis = EphVisibility::combined(eph);
            let rows = self
                .cached_load_as(CacheBranch::Combined, limit, build(&vis))
                .await?;
            return Ok(rows.as_ref().clone());
        }

        // Loader-level algebraic short-circuit: with an EMPTY chain the
        // eph branch is `visibility AND guard` = `col = ANY($roots) AND
        // NOT(all cols = ANY($roots))` — a contradiction, so it provably
        // returns zero rows.  This is a uniform rule of the cache layer
        // (branch algebra), not per-verb overlay peeking; it saves one
        // guaranteed-empty roundtrip per family on every plain query plus
        // the dead cache entry it would store.
        if !eph.has_chain() {
            let persistent = self
                .cached_load_as(
                    CacheBranch::Persistent,
                    limit,
                    build(&EphVisibility::root_only(eph)),
                )
                .await?;
            return Ok(persistent.as_ref().clone());
        }

        let evis = EphVisibility::eph_touching(eph);
        let eph_query = build(&evis);
        debug_assert!(
            evis.guard_was_taken(),
            "eph-branch query built without applying vis.guard()"
        );
        // The branches are independent (separate pool connections on
        // misses); run them concurrently.
        let (persistent, ephemeral) = tokio::try_join!(
            self.cached_load_as(
                CacheBranch::Persistent,
                limit,
                build(&EphVisibility::root_only(eph))
            ),
            self.cached_load_as(CacheBranch::Ephemeral, limit, eph_query),
        )?;

        let mut seen = std::collections::HashSet::with_capacity(persistent.len() + ephemeral.len());
        let mut merged = Vec::with_capacity(persistent.len() + ephemeral.len());
        for row in persistent.iter().chain(ephemeral.iter()) {
            if seen.insert(row.row_key()) {
                merged.push(row.clone());
            }
        }
        Ok(merged)
    }
}
