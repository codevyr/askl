//! Point reads outside the statement engine: file contents, name
//! suggestions and checks, projects, source files and root layers.

use super::*;

/// One row of [`Index::instances_matching`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedInstance {
    pub instance: i64,
    pub symbol: i64,
    pub name: String,
    pub symbol_type: i32,
    pub project: i32,
}

impl MatchedInstance {
    /// The instance matched.
    pub fn instance_id(&self) -> SymbolInstanceId {
        SymbolInstanceId::of_column(self.instance)
    }
}

/// What the index of one project stated when it was uploaded
/// ([`Index::what_projects_state`]).
///
/// AN INDEX THAT STATES NOTHING CANNOT BE ASKED BY WHAT IT DID NOT STATE.  A
/// role word answers nothing on an index whose references state no role, and
/// a relation word answers nothing on one that has no such rows; either
/// answer looks like a fact about the code and is one about the index.
/// The roles and relations are observations of the upload's rows, never
/// claims about an indexer; `states_bodies` is the one claim, made by the
/// index itself, because no row can show that a missing range is meant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectStates {
    pub project: i32,
    pub name: String,
    /// Some ordinary reference states a role.
    pub states_roles: bool,
    /// Some row is a `declares` relation.
    pub has_declares: bool,
    /// Some row is a `holds` relation.
    pub has_holds: bool,
    /// The whole upload claimed that an instance without a content range
    /// has no body.  Unlike the three above, a claim of the index, not an
    /// observation of its rows; false is "not stated", and then a missing
    /// range says nothing.
    pub states_bodies: bool,
}

impl ProjectStates {
    /// The index has rows of `relation`.
    pub fn has(&self, relation: crate::roles::Relation) -> bool {
        match relation {
            crate::roles::Relation::Declares => self.has_declares,
            crate::roles::Relation::Holds => self.has_holds,
        }
    }
}

impl Index {
    /// Load the root layers of all (non-canary) projects — id plus identity
    /// hash — through the SQL result cache, so per-request resolution is a
    /// RAM hit and the same epoch clear that index mutations already perform
    /// invalidates it.  Ids feed visibility binds via [`EphContext::rooted`];
    /// hashes feed the root-shard salt (see [`root_shard_hash`]).
    pub async fn load_root_layers(&self) -> Result<Vec<RootLayer>> {
        use crate::schema_diesel::{layers, projects};

        let rows: std::sync::Arc<Vec<(i64, i32, String, Vec<u8>)>> = self
            .cached_load(
                projects::table
                    .inner_join(layers::table.on(layers::id.eq(projects::root_layer_id)))
                    .filter(projects::id.gt(0))
                    .order(projects::root_layer_id.asc())
                    .select((
                        projects::root_layer_id,
                        projects::id,
                        projects::project_name,
                        layers::hash,
                    )),
            )
            .await
            .map_err(|e| anyhow::anyhow!("Failed to load root layers: {}", e))?;

        Ok(rows
            .iter()
            .map(|(id, project_id, name, hash)| RootLayer {
                id: *id,
                project_id: *project_id,
                name: name.clone(),
                hash: hash.clone(),
            })
            .collect())
    }

    /// The object ids among `object_ids` that `eph` sees: in its visible
    /// layers, as every read of the statement.  Used by `layer { … }`
    /// validation to refuse, at the literal that wrote it, an object id the
    /// request does not see, whether it exists in a layer the request does
    /// not see or nowhere: the answer is the same, so it tells nothing of
    /// the other layers.  (The per-root insert SQL keeps the rows of its own
    /// project only, so without the refusal a mistyped object id would
    /// commit hollow cache layers, keyed by their inputs and so sticky,
    /// with no diagnostic.)
    pub async fn load_visible_objects(
        &self,
        object_ids: &[i32],
        eph: &EphContext,
    ) -> Result<std::collections::HashSet<i32>> {
        use crate::schema_diesel::objects;

        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let query = objects::table
            .filter(objects::id.eq_any(object_ids))
            .filter(objects::layer.eq_any(eph.visible_ids()))
            .select(objects::id);
        let rows: Vec<i32> = super::sql_trace::record(SqlPath::DirectLoad, &query)
            .time(query.load(&mut *connection))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to load objects: {}", e))?;

        Ok(rows.into_iter().collect())
    }

    /// The symbol ids among `symbol_ids` that `eph` sees: in its visible
    /// layers (the roots and their chains, as every read of the statement).
    /// Used by `layer { … }` validation to refuse, at the literal that wrote
    /// it, a symbol id the request does not see, whether it exists in a
    /// layer the request does not see or nowhere: the answer is the same, so
    /// it tells nothing of the other layers, and a literal cannot attach a
    /// row to a symbol the request does not see.
    pub async fn load_visible_symbols(
        &self,
        symbol_ids: &[i64],
        eph: &EphContext,
    ) -> Result<std::collections::HashSet<i64>> {
        use crate::schema_diesel::symbols;

        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let query = symbols::table
            .filter(symbols::id.eq_any(symbol_ids))
            .filter(symbols::layer.eq_any(eph.visible_ids()))
            .select(symbols::id);
        let rows: Vec<i64> = super::sql_trace::record(SqlPath::DirectLoad, &query)
            .time(query.load(&mut *connection))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to load symbols: {}", e))?;

        Ok(rows.into_iter().collect())
    }

    pub async fn get_file_contents(&self, object_id: FileId) -> Result<String> {
        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        Self::get_file_contents_on(&mut *connection, object_id).await
    }

    /// Suggest indexed symbol names close to `query`, for "did you mean?" when a
    /// name selector matched nothing. Uses pg_trgm `word_similarity` (GIN-indexed
    /// via `<%`) against both the full `name` and the normalized `leaf_name`, so a
    /// typed leaf token (`allocateNode`) can still surface a compound symbol
    /// (`(*cache).allocateNode`). Scoped to the visible projects; empty scope or a
    /// blank query returns nothing.
    ///
    /// Routed through [`Index::cached_load`] so repeated bad-name probes hit the
    /// RAM result cache; the cache is keyed on the rendered SQL+binds (query text,
    /// project ids, limit) and cleared on index mutation, so suggestions stay
    /// consistent after a reindex. Binds are owned so the query is `'static`.
    /// `visible_ids` = the visible layer set (`eph.visible_ids()`); suggestions
    /// are restricted to it via `s.layer = ANY(...)`, so they agree with the
    /// `has_symbol_matching` existence probe (which applies the same visibility)
    /// rather than returning names from hidden/superseded layers.
    ///
    /// Uses pg_trgm `word_similarity` via `<%` (GIN-accelerated). The match floor
    /// is the session `pg_trgm.word_similarity_threshold` default (0.6); we never
    /// `SET` it, so it is deterministic. Lowering it for more short-typo recall
    /// would need a txn-scoped `SET LOCAL` (the GIN `<%` operator is threshold-
    /// bound) and is deferred.
    ///
    /// Each name comes with the symbol types it is declared as, so a caller
    /// can offer a selector that matches it: a file is not found by its bare
    /// name.
    pub async fn suggest_symbol_names(
        &self,
        query: &str,
        project_ids: &[i32],
        visible_ids: &[i64],
        limit: usize,
    ) -> Result<Vec<(String, Vec<i32>)>> {
        use diesel::sql_types::{Array, BigInt, Integer, Text};

        if query.trim().is_empty() || project_ids.is_empty() {
            return Ok(Vec::new());
        }

        let sql = r#"
            SELECT name, MAX(score)::float8 AS score,
                   array_agg(DISTINCT symbol_type ORDER BY symbol_type) AS symbol_types
            FROM (
                SELECT s.name AS name,
                       s.symbol_type AS symbol_type,
                       GREATEST(
                           word_similarity($1, s.name),
                           word_similarity($1, s.leaf_name)
                       ) AS score
                FROM index.symbols s
                WHERE s.project_id = ANY($2)
                  AND s.layer = ANY($3)
                  AND ($1 <% s.name OR $1 <% s.leaf_name)
            ) t
            GROUP BY name
            ORDER BY score DESC, char_length(name) ASC, name ASC
            LIMIT $4
        "#;

        let read_limit = ReadLimit::rows(limit as i64);
        let sql_query = diesel::sql_query(sql)
            .bind::<Text, _>(query.to_string())
            .bind::<Array<Integer>, _>(project_ids.to_vec())
            .bind::<Array<BigInt>, _>(visible_ids.to_vec())
            .bind::<Integer, _>(read_limit.get() as i32);

        let rows: std::sync::Arc<Vec<NameSuggestionRow>> =
            self.cached_load_limited(read_limit, sql_query).await?;

        Ok(rows
            .iter()
            .map(|r| (r.name.clone(), r.symbol_types.clone()))
            .collect())
    }

    /// Raw file bytes, exactly as indexed — no lossy UTF-8 conversion, so byte
    /// offsets stored in the index line up with the returned content. Preferred
    /// when offsets must stay exact (e.g. rendering `file:line` locations).
    pub async fn get_file_contents_bytes(&self, object_id: FileId) -> Result<Vec<u8>> {
        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        Self::get_file_contents_bytes_on(&mut *connection, object_id).await
    }

    /// Same as [`Index::get_file_contents`], but on a caller-supplied
    /// connection — for deferred populate closures running inside an
    /// [`EphTransaction`] (see [`Index::search_content_matches_on`]).
    pub async fn get_file_contents_on(
        connection: &mut AsyncPgConnection,
        object_id: FileId,
    ) -> Result<String> {
        let content = Self::get_file_contents_bytes_on(connection, object_id).await?;
        Ok(String::from_utf8_lossy(&content).to_string())
    }

    /// Raw file bytes on a caller-supplied connection. The `String` variants are
    /// lossy on non-UTF-8 content and must not be used where byte offsets matter.
    pub async fn get_file_contents_bytes_on(
        connection: &mut AsyncPgConnection,
        object_id: FileId,
    ) -> Result<Vec<u8>> {
        let object_id: i32 = object_id.into();
        let query = diesel::sql_query(
            r#"
            SELECT COALESCE(oc.content, cs.content) AS content
            FROM index.objects o
            LEFT JOIN index.object_contents oc ON oc.object_id = o.id
            LEFT JOIN index.content_store cs ON cs.content_hash = o.content_hash
            WHERE o.id = $1
              AND o.id > 0
            "#,
        )
        .bind::<diesel::sql_types::Integer, _>(object_id);
        let result: Option<Vec<u8>> = super::sql_trace::record(SqlPath::DirectLoad, &query)
            .time(query.get_result::<ContentRow>(&mut *connection))
            .await
            .optional()
            .map_err(|e| anyhow::anyhow!("Failed to query file contents: {}", e))?
            .map(|row| row.content);

        match result {
            Some(content) => Ok(content),
            None => Err(anyhow::anyhow!(
                "File contents not found for object_id {}",
                object_id
            )),
        }
    }

    /// Does any symbol match `filter` under the current visibility? A lean
    /// existence probe: the *current* query only (no parents/children joins,
    /// unlike `find_symbol`) with `LIMIT 1`, so it never materialises the full
    /// match set. Reuses the same visibility + composite-filter machinery, so a
    /// name filter here matches exactly what a selector would. Cache-integrated.
    pub async fn has_symbol_matching(
        &self,
        filter: &NodePredicate,
        eph: &EphContext,
    ) -> Result<bool> {
        let rows: Vec<(Symbol, SymbolInstance, Object, Project)> = self
            .cached_load_partitioned(eph, None, |vis| {
                let mut q = build_current_query(vis);
                if let Some(expr) = filter.compose_current(vis) {
                    q = q.filter(expr);
                }
                q.limit(1)
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to probe symbol existence: {}", e))?;
        Ok(!rows.is_empty())
    }

    /// The distinct names of the symbols `filter` matches, sorted.
    ///
    /// For messages, not for selections: the caller passes an id leaf over
    /// instances it already holds and wants to say what they are.  Bounded
    /// like every other read.
    pub async fn symbol_names_matching(
        &self,
        filter: &NodePredicate,
        eph: &EphContext,
    ) -> Result<Vec<String>> {
        let names: std::collections::BTreeSet<String> = self
            .instances_matching(filter, eph)
            .await?
            .into_iter()
            .map(|row| row.name)
            .collect();
        Ok(names.into_iter().collect())
    }

    /// The instances `filter` matches, each with what a message needs to say
    /// about it: its symbol, that symbol's name and type, and its project.
    ///
    /// The read behind [`Self::symbol_names_matching`], for a caller that has
    /// to tell the rows apart (by symbol, by project) before naming them.
    /// Bounded like every other read.
    pub async fn instances_matching(
        &self,
        filter: &NodePredicate,
        eph: &EphContext,
    ) -> Result<Vec<MatchedInstance>> {
        let read_limit = ReadLimit::of(eph);
        let rows: Vec<(Symbol, SymbolInstance, Object, Project)> = self
            .cached_load_partitioned(eph, Some(read_limit), |vis| {
                let mut q = build_current_query(vis);
                if let Some(expr) = filter.compose_current(vis) {
                    q = q.filter(expr);
                }
                q.limit(read_limit.get())
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to read matching instances: {}", e))?;
        Ok(rows
            .into_iter()
            .map(|(symbol, instance, _, project)| MatchedInstance {
                instance: instance.id,
                symbol: symbol.id,
                name: symbol.name,
                symbol_type: symbol.symbol_type,
                project: project.id,
            })
            .collect())
    }

    /// What each project's index states, by project id.
    ///
    /// Stored with the project at ingest (migrations `2026-11-22-000002`
    /// and `2026-12-22-000001`), so asking costs one small cached read and no
    /// look at the references.  The cache is cleared by every upload, as it
    /// is for anything else an upload changes.
    pub async fn what_projects_state(&self) -> Result<Vec<ProjectStates>> {
        use crate::schema_diesel::projects;

        let rows: std::sync::Arc<Vec<(i32, String, bool, bool, bool, bool)>> = self
            .cached_load(projects::table.order(projects::id.asc()).select((
                projects::id,
                projects::project_name,
                projects::states_roles,
                projects::has_declares,
                projects::has_holds,
                projects::states_bodies,
            )))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to read what the indices state: {}", e))?;
        Ok(rows
            .iter()
            .map(
                |(project, name, states_roles, has_declares, has_holds, states_bodies)| {
                    ProjectStates {
                        project: *project,
                        name: name.clone(),
                        states_roles: *states_roles,
                        has_declares: *has_declares,
                        has_holds: *has_holds,
                        states_bodies: *states_bodies,
                    }
                },
            )
            .collect())
    }

    /// Check if a symbol exists in the visible layer set (roots ∪ chain).
    pub async fn symbol_exists(&self, symbol_id: i64, eph: &EphContext) -> Result<bool> {
        use crate::schema_diesel::symbols;

        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let exists = symbols::table
            .filter(symbols::id.eq(symbol_id))
            .filter(symbols::layer.eq_any(eph.visible_ids()))
            .select(symbols::id)
            .first::<i64>(&mut *connection)
            .await
            .optional()
            .map_err(|e| anyhow::anyhow!("Failed to check symbol existence: {}", e))?;

        Ok(exists.is_some())
    }

    /// Find file objects whose `filesystem_path` equals `path` or ends with it on
    /// a **segment boundary** (`fs/read_write.c` matches `/p/fs/read_write.c`, not
    /// `/p/ecryptfs/read_write.c`), optionally filtered by project name.  Takes a
    /// caller-supplied connection: the only caller is loc's deferred populate
    /// closure, which runs inside an [`EphTransaction`] and must not check out a
    /// second pool connection while the layer's row lock is held (see
    /// [`Index::search_content_matches_on`]).
    ///
    /// Layer-sharded like [`Index::search_content_matches_on`]: `visible_layers`
    /// scopes the resolution to a layer set (the root shard binds the root
    /// ids, an eph shard binds its own layer), and `eph_branch` adds the
    /// eph-disjointness guard (`objects.layer < 0` — negative layers are
    /// ephemeral) so an eph shard only ever sees eph-layer objects.
    pub async fn find_objects_by_path_on(
        connection: &mut AsyncPgConnection,
        path: &str,
        project_name: Option<&str>,
        visible_layers: &[i64],
        eph_branch: bool,
    ) -> Result<Vec<(FileId, crate::symbols::ProjectId)>> {
        use crate::schema_diesel::*;

        let escaped = super::mixins::escape_like(path);
        let mut query = objects::table
            .inner_join(projects::table.on(projects::id.eq(objects::project_id)))
            // Exact path, or a suffix on a segment boundary ("…/<path>"); the
            // leading-slash guard is what keeps `fs/x` off `.../ecryptfs/x`.
            .filter(
                objects::filesystem_path
                    .eq(path)
                    .or(objects::filesystem_path.like(format!("%/{}", escaped))),
            )
            // Scope to the shard's visible layer set (root ids for the root
            // shard, its own layer for an eph shard).
            .filter(objects::layer.eq_any(visible_layers))
            .select((objects::id, projects::id))
            .into_boxed::<Pg>();

        if let Some(name) = project_name {
            query = query.filter(projects::project_name.eq(name));
        }

        // Eph-disjointness guard: an eph shard scans ephemeral objects
        // only (`objects.layer < 0`), so a root-shard object never
        // double-counts as an eph-shard object.
        if eph_branch {
            query = query.filter(objects::layer.lt(0));
        }

        let results = super::sql_trace::record(SqlPath::DirectLoad, &query)
            .time(query.load::<(i32, i32)>(&mut *connection))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to find objects by path: {}", e))?;

        Ok(results
            .into_iter()
            .map(|(obj_id, proj_id)| (FileId::new(obj_id), crate::symbols::ProjectId::new(proj_id)))
            .collect())
    }

    /// Resolve a source file by exact path or by a path *suffix on a segment
    /// boundary*, optionally within one project — `fs/read_write.c` resolves
    /// `/proj/fs/read_write.c` but not `/proj/fs/ecryptfs/read_write.c` (where the
    /// suffix would fall mid-segment). Built with the query DSL (no raw SQL) and
    /// routed through [`Index::cached_load`], so repeated `askl_read`s hit the RAM
    /// cache; index mutations purge it. Results are exact-first then shortest-path,
    /// so the best candidate leads. The `filesystem_path LIKE '%/…'` predicate is
    /// served by the `objects_filesystem_path_trgm_idx` GIN index.
    pub async fn resolve_source_file(
        &self,
        path: &str,
        project_name: Option<&str>,
    ) -> Result<Vec<ResolvedSourceFile>> {
        use crate::schema_diesel::*;

        // Segment-boundary suffix: exact path, or "…/<path>". LIKE wildcards in
        // the path are escaped so `_`/`%` stay literal.
        let exact = path.to_string();
        let boundary = format!("%/{}", super::mixins::escape_like(path));

        let mut query = objects::table
            .inner_join(projects::table.on(projects::id.eq(objects::project_id)))
            .filter(projects::id.gt(0))
            .filter(
                objects::filesystem_path
                    .eq(exact.clone())
                    .or(objects::filesystem_path.like(boundary)),
            )
            .select((
                objects::id,
                projects::project_name,
                objects::filesystem_path,
            ))
            // Exact matches first so the LIMIT never drops them; the full
            // exact-then-shortest ordering is finalized in Rust below.
            .order(objects::filesystem_path.eq(exact.clone()).desc())
            .limit(RESOLVE_SOURCE_FILE_LIMIT.get())
            .into_boxed::<Pg>();

        if let Some(name) = project_name {
            query = query.filter(projects::project_name.eq(name.to_string()));
        }

        let rows: std::sync::Arc<Vec<(i32, String, String)>> = self
            .cached_load_limited(RESOLVE_SOURCE_FILE_LIMIT, query)
            .await?;

        let mut resolved: Vec<ResolvedSourceFile> = rows
            .iter()
            .map(
                |(object_id, project_name, filesystem_path)| ResolvedSourceFile {
                    object_id: FileId::new(*object_id),
                    project_name: project_name.clone(),
                    filesystem_path: filesystem_path.clone(),
                },
            )
            .collect();
        // Best candidate first: exact match, then shortest path, then name.
        resolved.sort_by(|a, b| {
            let a_exact = a.filesystem_path == exact;
            let b_exact = b.filesystem_path == exact;
            b_exact
                .cmp(&a_exact)
                .then_with(|| a.filesystem_path.len().cmp(&b.filesystem_path.len()))
                .then_with(|| a.filesystem_path.cmp(&b.filesystem_path))
        });
        Ok(resolved)
    }
}

/// One source file resolved by [`Index::resolve_source_file`] from a (possibly
/// partial) path — carries the canonical `filesystem_path` so `askl_read` can
/// show it and disambiguate multiple matches.
#[derive(Debug, Clone)]
pub struct ResolvedSourceFile {
    pub object_id: FileId,
    pub project_name: String,
    pub filesystem_path: String,
}

/// Cap on candidates returned by [`Index::resolve_source_file`]; exact matches
/// are ordered first so the cap can only drop surplus boundary matches.
const RESOLVE_SOURCE_FILE_LIMIT: ReadLimit = ReadLimit::rows(50);

/// One "did you mean?" suggestion from [`Index::suggest_symbol_names`].
/// `QueryableByName` maps only the columns it declares, so the query's
/// `score` (used for `ORDER BY` only) is intentionally not a field here.
#[derive(diesel::QueryableByName, Debug, Clone, PartialEq)]
pub struct NameSuggestionRow {
    #[diesel(sql_type = diesel::sql_types::Text)]
    pub name: String,
    #[diesel(sql_type = diesel::sql_types::Array<diesel::sql_types::Integer>)]
    pub symbol_types: Vec<i32>,
}
