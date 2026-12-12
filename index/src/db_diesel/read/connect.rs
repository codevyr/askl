//! Pools, sessions and constructors of [`Index`], and the test fixtures
//! a test database is loaded from.

use super::*;

/// Default budget for the SQL result cache (256 MiB) — used by the server
/// (`--sql-cache-bytes` default) and by the test harness, which enables the
/// cache explicitly.  Plain constructors (`from_pool`, `connect`) create a
/// DISABLED cache: correctness of a warm cache depends on the mutation
/// side clearing the SAME instance (see `from_pool_with_cache`), and a
/// silently-enabled private cache in embedder/tooling code would serve
/// stale results after any out-of-band mutation.
pub const DEFAULT_SQL_CACHE_BYTES: usize = 256 * 1024 * 1024;

/// SQL the bb8 pool must run on every checkout.  `EphTransaction::Drop` is
/// synchronous (cannot issue an async `ROLLBACK` itself); cleanup of a
/// transaction left open by a cancelled / `?`-returned future depends
/// entirely on this query running before the connection is handed to the
/// next caller.  Bb8's `RecyclingMethod::Fast` (the default) does *not*
/// run cleanup; `CustomQuery(EPH_POOL_RECYCLING_QUERY.into())` does.
///
/// All three pool-builder sites — `Index::build_async_manager` (this
/// crate) and the two pools in `askld/src/bin/askld/server.rs` — must
/// use [`eph_pool_manager_config`] (which applies this constant).
/// Changing the value or the manager config without updating *all* sites
/// silently disarms ephemeral-layer cancellation safety; see the rustdoc
/// on [`Index::with_eph_layer`] for the load-bearing contract.
pub const EPH_POOL_RECYCLING_QUERY: &str = "ROLLBACK";

/// Server-side backstop for abandoned layer transactions.  The recycling
/// ROLLBACK above only runs when the abandoned connection is next checked
/// out — until then the connection sits idle in bb8 with its transaction
/// open and the `layers` row lock held, blocking every concurrent
/// identical query.  Deferred populates made this window as long as the
/// whole content scan, so cap it: Postgres kills a session idle inside a
/// transaction for longer than this, releasing the lock.  Legitimate
/// populates are *active* (running SQL) during their long stretches; their
/// idle-in-transaction gaps between statements are milliseconds, so 60s is
/// generous.  Convoying of concurrent identical cold queries behind the
/// row lock is intentional (it dedups the expensive work) — size the pool
/// with that in mind.
pub const EPH_POOL_IDLE_IN_TXN_TIMEOUT: &str = "60s";

/// A PLAN IS MADE FOR THE VALUES IT IS GIVEN.
///
/// Every read here binds arrays -- the ids of a selection, the visible
/// layers -- and how long those arrays are is what decides the right plan.
/// Postgres, left at `plan_cache_mode = auto`, stops asking after a prepared
/// statement's fifth execution on a connection: it keeps one generic plan,
/// costed as if every array held ten elements.  For `find_edges_between` over
/// 1,571 instances that plan is a cross join of candidates and targets, 2.3
/// million index probes, 2,090 ms where the plan made for the real arrays
/// takes 239 ms.  Which of the two a query got depended on which pooled
/// connection it drew and how often that connection had run the statement,
/// so the same query took 0.4 s after a restart and 2 s a minute later.
///
/// Planning every execution costs 2-15 ms on the widest statements.
pub const POOL_PLAN_CACHE_MODE: &str = "force_custom_plan";

/// THE ENGINE READS WITHOUT JIT.  Postgres compiles a plan whose ESTIMATED
/// cost passes the JIT thresholds and caches nothing: every execution pays
/// it.  Bounded reads estimated at their `LIMIT` crossed them (49 of the 223
/// kernel and kubernetes plans saved in units A4 to A4d); one read of
/// `"Run" { func { "Errorf" } }` took 1,018 ms of which 996 JIT, for 20 ms
/// of work -- and which reads crossed flipped with each restart's
/// statistics.  On the day it was turned off (2026-12-03) the gain was
/// small: 19 of 754 statements of the perf corpus had JIT, about 10 ms each.
pub const POOL_JIT: &str = "off";

/// What every pooled session is told when it opens: the idle-in-transaction
/// backstop, the plan cache mode and JIT off.  Every `custom_setup` calls
/// this -- a replaced `custom_setup` does not compose with the one it
/// replaces, and the settings were once repeated by hand at each site.
pub async fn setup_pool_session(
    conn: &mut AsyncPgConnection,
) -> std::result::Result<(), diesel::ConnectionError> {
    use diesel_async::SimpleAsyncConnection;
    conn.batch_execute(&format!(
        "SET idle_in_transaction_session_timeout = '{EPH_POOL_IDLE_IN_TXN_TIMEOUT}'; \
         SET plan_cache_mode = {POOL_PLAN_CACHE_MODE}; \
         SET jit = {POOL_JIT}"
    ))
    .await
    .map_err(diesel::ConnectionError::CouldntSetupConfiguration)
}

/// The one true `ManagerConfig` for pools that touch ephemeral layers:
/// checkout-recycling ROLLBACK plus the session settings of
/// [`setup_pool_session`].  Every pool-builder site must use this instead of
/// hand-rolling a config, so the sites cannot drift apart.
pub fn eph_pool_manager_config() -> ManagerConfig<AsyncPgConnection> {
    use diesel_async::AsyncConnection;
    use futures::FutureExt;
    let mut config = ManagerConfig::default();
    config.recycling_method = RecyclingMethod::CustomQuery(EPH_POOL_RECYCLING_QUERY.into());
    config.custom_setup = Box::new(|url| {
        async move {
            let mut conn = AsyncPgConnection::establish(url).await?;
            setup_pool_session(&mut conn).await?;
            Ok(conn)
        }
        .boxed()
    });
    config
}

impl Index {
    /// Plain constructor: SQL result cache DISABLED (see
    /// [`DEFAULT_SQL_CACHE_BYTES`] docs for why).  Enable via
    /// [`Index::with_sql_cache`] or construct through
    /// [`Index::from_pool_with_cache`] with an instance shared with the
    /// mutation side.
    pub fn from_pool(pool: bb8::Pool<AsyncPgConnection>) -> Self {
        Self::from_pool_with_cache(pool, super::sql_cache::SqlResultCache::new(0))
    }

    /// Builder-style override of the SQL result cache (used by the test
    /// harness to run the suite cache-ON with per-fixture instances).
    pub fn with_sql_cache(
        mut self,
        sql_cache: std::sync::Arc<super::sql_cache::SqlResultCache>,
    ) -> Self {
        self.sql_cache = sql_cache;
        self
    }

    /// Construct with an explicit (possibly shared) SQL result cache — the
    /// server hands the same instance to `IndexStore` so the mutation side
    /// clears the cache the query side reads.
    pub fn from_pool_with_cache(
        pool: bb8::Pool<AsyncPgConnection>,
        sql_cache: std::sync::Arc<super::sql_cache::SqlResultCache>,
    ) -> Self {
        Self {
            pool,
            database_url: None,
            sql_cache,
        }
    }

    pub fn sql_cache(&self) -> &std::sync::Arc<super::sql_cache::SqlResultCache> {
        &self.sql_cache
    }

    fn build_async_manager(database_url: &str) -> AsyncDieselConnectionManager<AsyncPgConnection> {
        AsyncDieselConnectionManager::new_with_config(database_url, eph_pool_manager_config())
    }

    pub async fn connect(database_url: &str) -> Result<Self> {
        // Run migrations with a sync connection
        {
            let connection = &mut <PgConnection as diesel::Connection>::establish(database_url)
                .map_err(|e| anyhow::anyhow!("Failed to establish connection: {}", e))?;
            connection
                .run_pending_migrations(super::MIGRATIONS)
                .map_err(|e| anyhow::anyhow!("Failed to run migrations: {}", e))?;
        }

        let manager = Self::build_async_manager(database_url);
        let pool = bb8::Pool::builder()
            .test_on_check_out(false)
            .build(manager)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to create connection pool: {}", e))?;
        let index = Self {
            pool,
            database_url: Some(database_url.to_string()),
            sql_cache: super::sql_cache::SqlResultCache::new(0),
        };
        index.validate_canary().await?;
        Ok(index)
    }

    /// Confirm the canary row exists.  The canary is load-bearing for the
    /// leak-detection defence; running without it silently disables
    /// `Selection::has_eph_leak` / `Checked::new` as detectors (they keep
    /// running, just have nothing to catch).  Call this after migrations
    /// have run and the pool is ready.
    pub async fn validate_canary(&self) -> Result<()> {
        use crate::schema_diesel::layers;
        use diesel::dsl::count_star;
        use diesel_async::RunQueryDsl;
        let mut connection = self.pool.get().await.map_err(|e| {
            anyhow::anyhow!("Failed to get connection for canary validation: {}", e)
        })?;
        let c: i64 = layers::table
            .filter(layers::id.eq(super::selection::CANARY_LAYER_ID))
            .filter(layers::kind.eq(EphLayerKind::Canary.as_str()))
            .select(count_star())
            .get_result(&mut *connection)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to validate canary row: {}", e))?;
        if c != 1 {
            anyhow::bail!(
                "canary row missing from index.layers (kind='{}', id={}); \
                 leak detection is not armed. Re-apply the layers migration.",
                EphLayerKind::Canary.as_str(),
                super::selection::CANARY_LAYER_ID,
            );
        }
        Ok(())
    }

    /// Connect and load test data using a direct connection for DDL work,
    /// then create a fresh pool. This avoids stale prepared statement caches
    /// that occur when DDL (revert+rerun migrations) happens on pooled connections.
    pub async fn connect_with_test_input(database_url: &str, input_path: &str) -> Result<Self> {
        // Use a direct connection for all DDL + data loading so the pool
        // never sees stale prepared statements.
        {
            let connection = &mut <PgConnection as diesel::Connection>::establish(database_url)
                .map_err(|e| anyhow::anyhow!("Failed to establish connection: {}", e))?;

            connection
                .revert_all_migrations(super::MIGRATIONS)
                .map_err(|e| anyhow::anyhow!("Failed to revert migrations: {}", e))?;
            connection
                .run_pending_migrations(super::MIGRATIONS)
                .map_err(|e| anyhow::anyhow!("Failed to run migrations: {}", e))?;

            Self::load_sql(connection, input_path);
        }

        let manager = Self::build_async_manager(database_url);
        let pool = bb8::Pool::builder()
            .test_on_check_out(false)
            .build(manager)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to create connection pool: {}", e))?;
        Ok(Self {
            pool,
            database_url: Some(database_url.to_string()),
            sql_cache: super::sql_cache::SqlResultCache::new(0),
        })
    }

    pub const TEST_INPUT_A: &'static str = "test_input_a.sql";
    pub const TEST_INPUT_B: &'static str = "test_input_b.sql";
    pub const TEST_INPUT_MODULES: &'static str = "test_input_modules.sql";
    pub const TEST_INPUT_SYMBOL_TOKENS: &'static str = "test_input_symbol_tokens.sql";
    pub const TEST_INPUT_CONTAINMENT: &'static str = "test_input_containment.sql";
    pub const TEST_INPUT_TREE_BROWSER: &'static str = "test_input_tree_browser.sql";
    pub const TEST_INPUT_NESTED_FUNC: &'static str = "test_input_nested_func.sql";
    pub const TEST_INPUT_TYPE_FILTER: &'static str = "test_input_type_filter.sql";
    pub const TEST_INPUT_REFERENCE_ROLES: &'static str = "test_input_reference_roles.sql";
    pub const TEST_INPUT_RELATION_ROWS: &'static str = "test_input_relation_rows.sql";
    pub const TEST_INPUT_WITNESS: &'static str = "test_input_witness.sql";
    pub const TEST_INPUT_ROLE_WORDS: &'static str = "test_input_role_words.sql";
    pub const TEST_INPUT_STRUCT_FIELDS: &'static str = "test_input_struct_fields.sql";
    pub const TEST_INPUT_NAME_IN_MANY_STRUCTS: &'static str = "test_input_name_in_many_structs.sql";
    pub const TEST_INPUT_MANY_OCCURRENCES_FEW_PAIRS: &'static str =
        "test_input_many_occurrences_few_pairs.sql";
    pub const TEST_INPUT_ESCALATION: &'static str = "test_input_escalation.sql";
    pub const TEST_INPUT_REF_IDENTITY: &'static str = "test_input_ref_identity.sql";
    pub const TEST_INPUT_HIDDEN_CHILDREN: &'static str = "test_input_hidden_children.sql";
    pub const TEST_INPUT_ONE_NAME_MANY_FILES: &'static str = "test_input_one_name_many_files.sql";
    pub const TEST_INPUT_DERIVE_OUTCOMES: &'static str = "test_input_derive_outcomes.sql";
    pub const TEST_INPUT_RECURSIVE_MULTI_INSTANCE: &'static str =
        "test_input_recursive_multi_instance.sql";
    pub const TEST_INPUT_MANY_REFS_ONE_TARGET: &'static str = "test_input_many_refs_one_target.sql";
    pub const VERB_TEST: &'static str = "verb_test.sql";
    pub const TEST_INPUT_SEARCH: &'static str = "test_input_search.sql";
    pub const TEST_INPUT_ONE_NAME_TWO_PROGRAMS: &'static str =
        "test_input_one_name_two_programs.sql";
    pub const TEST_INPUT_ADVERSARIAL_CASES: &'static str = "test_input_adversarial_cases.sql";
    pub const TEST_INPUT_EXCLUSIONS: &'static str = "test_input_exclusions.sql";
    pub const TEST_INPUT_SLOT_CHAIN: &'static str = "test_input_slot_chain.sql";
    pub const TEST_INPUT_CONTAINER_NOTICES: &'static str = "test_input_container_notices.sql";

    fn load_sql(connection: &mut PgConnection, input_path: &str) {
        let sql = Self::TEST_FIXTURES
            .iter()
            .find_map(|(name, body)| (*name == input_path).then_some(*body))
            .unwrap_or_else(|| panic!("Unknown test fixture: {}", input_path));
        connection
            .batch_execute(sql)
            .map_err(|e| anyhow::anyhow!("Failed to execute SQL file '{}': {}", input_path, e))
            .unwrap();
        Self::number_fixture_tree(connection);
    }

    /// Give fixture instances their DFS interval and depth.
    ///
    /// Production data gets these from the indexer, which walks the AST and so
    /// can order symbols a macro generates even though they share one extent.
    /// Fixtures have no such case -- their containment really is expressed by
    /// the ranges -- so derive the numbering from those instead of writing
    /// magic numbers into thirteen SQL files.
    ///
    /// A fixture that DOES need to express something ranges cannot (two
    /// co-extensive siblings, one nested inside the other) can set dfs_exit
    /// itself; anything already numbered is left alone.
    fn number_fixture_tree(connection: &mut PgConnection) {
        // Co-extensive instances are ordered broadest kind first, matching what
        // the indexer does when it slots a file under its module and directory.
        //
        // Depth comes from walking the preorder PARENT chain, not from counting
        // how many instances contain a node: in a co-extensive cluster every
        // member "contains" anything nested under any of them, which inflates
        // the count and breaks "a direct child is at depth + 1".
        const SQL: &str = "WITH RECURSIVE ranked AS ( SELECT si.id, si.object_id, si.offset_range, CASE st.name WHEN 'directory' THEN 0 WHEN 'module' THEN 1 WHEN 'file' THEN 2 ELSE 3 END AS kind_rank, row_number() OVER (PARTITION BY si.object_id ORDER BY lower(si.offset_range) NULLS FIRST, upper(si.offset_range) DESC NULLS LAST, CASE st.name WHEN 'directory' THEN 0 WHEN 'module' THEN 1 WHEN 'file' THEN 2 ELSE 3 END, si.id) AS pos FROM index.symbol_instances si JOIN index.symbols s ON s.id = si.symbol JOIN index.symbol_types st ON st.id = s.symbol_type ), parented AS ( SELECT r.id, r.object_id, r.pos, (SELECT p.id FROM ranked p WHERE p.object_id = r.object_id AND p.pos < r.pos AND p.offset_range @> r.offset_range AND (p.offset_range <> r.offset_range OR p.kind_rank < r.kind_rank) ORDER BY p.pos DESC LIMIT 1) AS parent_id FROM ranked r ), walked AS ( SELECT id, object_id, pos, 0 AS depth FROM parented WHERE parent_id IS NULL UNION ALL SELECT c.id, c.object_id, c.pos, w.depth + 1 FROM parented c JOIN walked w ON c.parent_id = w.id ), bounds AS ( SELECT d.id, d.depth, d.pos, COALESCE(MIN(n.pos) FILTER (WHERE n.pos > d.pos AND n.depth <= d.depth), MAX(n.pos) + 1) AS subtree_end FROM walked d JOIN walked n ON n.object_id = d.object_id GROUP BY d.id, d.depth, d.pos ) UPDATE index.symbol_instances si SET nesting_level = b.depth, dfs_enter = b.pos * 1024, dfs_exit = b.subtree_end * 1024 FROM bounds b WHERE si.id = b.id AND si.dfs_exit = 0";
        connection
            .batch_execute(SQL)
            .map_err(|e| anyhow::anyhow!("Failed to number fixture tree: {}", e))
            .unwrap();

        // Refs need numbering too, and by range rather than by walk: a fixture
        // states them as offsets, with no notion of which scope emitted them.
        // The owner is the innermost containing instance -- greatest dfs_enter
        // among the containers -- and the ref sits just inside it.
        const REFS_SQL: &str = "UPDATE index.symbol_refs sr SET dfs_enter = o.dfs_enter + 1, nesting_level = o.nesting_level + 1 FROM (SELECT DISTINCT ON (r.id) r.id AS ref_id, si.dfs_enter, si.nesting_level FROM index.symbol_refs r JOIN index.symbol_instances si ON si.object_id = r.from_object AND si.offset_range @> r.from_offset_range ORDER BY r.id, si.dfs_enter DESC) o WHERE sr.id = o.ref_id AND sr.dfs_enter = 0";
        connection
            .batch_execute(REFS_SQL)
            .map_err(|e| anyhow::anyhow!("Failed to number fixture refs: {}", e))
            .unwrap();
    }

    pub async fn load_test_input(&mut self, input_path: &str) -> Result<()> {
        let database_url = self
            .database_url
            .as_ref()
            .expect("load_test_input requires Index created via connect/connect_with_test_input");
        let connection = &mut <PgConnection as diesel::Connection>::establish(database_url)
            .map_err(|e| anyhow::anyhow!("Failed to establish connection: {}", e))?;

        connection.revert_all_migrations(super::MIGRATIONS).unwrap();
        connection
            .run_pending_migrations(super::MIGRATIONS)
            .unwrap();

        Self::load_sql(connection, input_path);

        // Rebuild the pool so all connections are fresh — DDL above
        // invalidated any prepared statements cached by existing connections.
        let manager = Self::build_async_manager(database_url);
        self.pool = bb8::Pool::builder()
            .test_on_check_out(false)
            .build(manager)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to rebuild pool: {}", e))?;

        Ok(())
    }
}
