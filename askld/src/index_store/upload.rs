use std::collections::{HashMap, HashSet};

use diesel::prelude::*;
use diesel::query_builder::DecoratableTarget;
use diesel::result::{DatabaseErrorKind, Error as DieselError};
use diesel::OptionalExtension;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use tracing::Instrument;

use crate::proto::askl::index::{
    ContentBatch, Object as UploadObject, Project as UploadProject, Symbol as UploadSymbol,
};
use index::schema_diesel as index_schema;
use index::symbols::symbol_path_and_leaf;

use super::{
    hash_bytes, normalize_full_path, IndexStore, NewContentStoreRow, NewObject, NewProject,
    NewProjectObjectChunk, NewProjectSymbolChunk, NewProjectWitnessObject, NewSymbol,
    NewSymbolInstance, NewSymbolRef, UploadError, UploadStatus, MAX_INSERT_ROWS,
    MAX_SYMBOL_INSERT_ROWS,
};

struct ObjectInsert {
    local_id: i64,
    content: Option<Vec<u8>>,
    row: NewObject,
}

impl IndexStore {
    /// Create a project skeleton (name + root_path only, no symbols).
    ///
    /// Returns `(project_id, resumed)`:
    /// - `resumed = false`: fresh project created
    /// - `resumed = true`: an existing `Uploading` project was found with matching
    ///   chunk totals; the caller should resume from where it left off
    ///
    /// Conflict rules:
    /// - `Uploading` + matching totals → resume (return existing id)
    /// - `Uploading` + mismatched totals → error (user should `--force`)
    /// - `Failed` / `Deleting` → delete zombie, create fresh
    /// - `Complete` → conflict error
    pub async fn upload_index(
        &self,
        upload: UploadProject,
        symbol_chunks_total: Option<i32>,
        object_chunks_total: Option<i32>,
    ) -> Result<(i32, bool), UploadError> {
        if !upload.symbols.is_empty() {
            return Err(UploadError::Invalid(
                "symbols must be uploaded via POST /v1/index/projects/{id}/symbols".to_string(),
            ));
        }
        let project_name = upload.project_name.trim().to_string();
        if project_name.is_empty() {
            return Err(UploadError::Invalid("project_name is required".to_string()));
        }
        let root_path = upload.root_path.trim().to_string();
        if root_path.is_empty() {
            return Err(UploadError::Invalid("root_path is required".to_string()));
        }
        if !root_path.starts_with('/') {
            return Err(UploadError::Invalid(
                "root_path must be an absolute path".to_string(),
            ));
        }

        let states_bodies = upload.states_bodies;

        let mut conn = self.get_upload_conn().await?;
        // Cancellation-safe invalidation: creating a project may cascade-
        // delete a zombie's persistent rows inside the transaction.
        let _clear = index::db_diesel::ClearOnDrop(self.sql_cache.clone());
        conn.transaction::<_, UploadError, _>(async move |conn| {
            create_project(
                conn,
                project_name,
                root_path,
                states_bodies,
                symbol_chunks_total,
                object_chunks_total,
            )
            .await
        })
        .await
    }

    /// Upload a single symbol chunk (seq N).
    ///
    /// Idempotent: if the chunk record already exists the symbols are not
    /// re-inserted and `Ok(())` is returned immediately.
    pub async fn upload_symbol_chunk(
        &self,
        project_id: i32,
        seq: i32,
        symbols: Vec<UploadSymbol>,
    ) -> Result<(), UploadError> {
        let mut conn = self.get_upload_conn().await?;
        // Chunk rows are query-visible immediately (queries do not filter
        // by upload_status), so each committed chunk must invalidate the
        // RAM cache — otherwise a warm cache freezes results at the first
        // mid-upload read until finalize.
        let _clear = index::db_diesel::ClearOnDrop(self.sql_cache.clone());
        conn.transaction::<_, UploadError, _>(async move |conn| {
            // Claim this chunk slot.
            let inserted = diesel::insert_into(index_schema::project_symbol_chunks::table)
                .values(NewProjectSymbolChunk { project_id, seq })
                .on_conflict_do_nothing()
                .execute(conn)
                .await?;

            if inserted == 0 {
                // Already committed — idempotent success.
                return Ok(());
            }

            let root_layer_id = root_layer_of(conn, project_id).await?;
            let symbol_rows = build_symbols(project_id, root_layer_id, &symbols)?;
            for chunk in symbol_rows.chunks(MAX_SYMBOL_INSERT_ROWS) {
                let chunk_vec: Vec<NewSymbol> = chunk.to_vec();
                diesel::insert_into(index_schema::symbols::table)
                    .values(chunk_vec)
                    .execute(conn)
                    .await
                    .map_err(|e| UploadError::Storage(e.to_string()))?;
            }
            Ok(())
        })
        .await
    }

    /// Upload a single object chunk (seq M).
    ///
    /// Idempotent: if the chunk record already exists the objects are not
    /// re-inserted and `Ok(())` is returned immediately.
    pub async fn upload_object_chunk(
        &self,
        project_id: i32,
        seq: i32,
        upload: UploadProject,
    ) -> Result<(), UploadError> {
        if !upload.symbols.is_empty() {
            return Err(UploadError::Invalid(
                "symbols must be uploaded in phase 1 (header) only".to_string(),
            ));
        }

        let mut conn = self.get_upload_conn().await?;
        let upload_span = tracing::info_span!("index_upload_object_chunk", seq);
        // See upload_symbol_chunk: committed chunk rows are query-visible.
        let _clear = index::db_diesel::ClearOnDrop(self.sql_cache.clone());
        conn.transaction::<_, UploadError, _>(async move |conn| {
            let inserted = diesel::insert_into(index_schema::project_object_chunks::table)
                .values(NewProjectObjectChunk { project_id, seq })
                .on_conflict_do_nothing()
                .execute(conn)
                .await?;

            if inserted == 0 {
                return Ok(());
            }

            do_upload_objects(conn, project_id, upload).await
        })
        .instrument(upload_span)
        .await
    }

    /// Mark an upload complete.
    ///
    /// Returns [`FinalizeOutcome`] rather than a bool so the post-commit
    /// statistics refresh below can fire on the *transition* only: a repeated
    /// finalize is idempotent and must not re-ANALYZE.
    pub async fn finalize_project(&self, project_id: i32) -> Result<FinalizeOutcome, UploadError> {
        let mut conn = self.get_upload_conn().await?;
        // Cancellation-safe invalidation: the RAM cache mirrors the DB-side
        // eph purge inside the transaction; the guard clears it on normal
        // completion AND if this future is dropped between COMMIT and the
        // return (the epoch check rejects inserts from loads that read
        // pre-mutation data).
        let _clear = index::db_diesel::ClearOnDrop(self.sql_cache.clone());
        let finalized = conn
            .transaction::<_, UploadError, _>(async move |conn| {
                let row: Option<(UploadStatus, Option<i32>, Option<i32>)> =
                    index_schema::projects::table
                        .filter(index_schema::projects::id.eq(project_id))
                        .select((
                            index_schema::projects::upload_status,
                            index_schema::projects::symbol_chunks_total,
                            index_schema::projects::object_chunks_total,
                        ))
                        .for_update()
                        .first(conn)
                        .await
                        .optional()?;

                match row {
                    None => Ok(FinalizeOutcome::NotFound),
                    Some((UploadStatus::Complete, _, _)) => Ok(FinalizeOutcome::AlreadyComplete),
                    Some((UploadStatus::Uploading, sym_total, obj_total)) => {
                        // Null-safe: only validate if totals were recorded (new protocol).
                        if let Some(total) = sym_total {
                            let committed: i64 = index_schema::project_symbol_chunks::table
                                .filter(
                                    index_schema::project_symbol_chunks::project_id.eq(project_id),
                                )
                                .count()
                                .get_result(conn)
                                .await?;
                            if committed != total as i64 {
                                return Err(UploadError::Invalid(format!(
                                    "{}/{} symbol chunks committed — upload incomplete",
                                    committed, total
                                )));
                            }
                        }
                        if let Some(total) = obj_total {
                            let committed: i64 = index_schema::project_object_chunks::table
                                .filter(
                                    index_schema::project_object_chunks::project_id.eq(project_id),
                                )
                                .count()
                                .get_result(conn)
                                .await?;
                            if committed != total as i64 {
                                return Err(UploadError::Invalid(format!(
                                    "{}/{} object chunks committed — upload incomplete",
                                    committed, total
                                )));
                            }
                        }
                        check_witness_objects(conn, project_id).await?;
                        diesel::update(
                            index_schema::projects::table
                                .filter(index_schema::projects::id.eq(project_id)),
                        )
                        .set(index_schema::projects::upload_status.eq(UploadStatus::Complete))
                        .execute(conn)
                        .await?;

                        // Persistent data has changed; drop the ephemeral layer
                        // cache atomically with the upload commit.  See
                        // `index::db_diesel::purge_eph_cache` for the rationale.
                        //
                        // **Invariant for future authors**: any *other* code
                        // path that mutates the persistent index (delete
                        // project, content-overwrite, schema-migrating data
                        // moves, …) must also call `purge_eph_cache` in the
                        // same transaction.  Stale `loc(...)` / `layer {…}`
                        // results would otherwise re-surface against the
                        // pre-mutation state.
                        let purged = index::db_diesel::purge_eph_cache(conn).await?;
                        tracing::info!(
                            project_id,
                            purged_layers = purged,
                            "purged ephemeral layer cache after project finalize"
                        );
                        Ok(FinalizeOutcome::Finalized)
                    }
                    Some((_, _, _)) => Err(UploadError::Conflict),
                }
            })
            .await?;

        // Post-commit, and only on the transition: an import has just changed
        // the persistent distribution — most sharply by introducing a new
        // `layer` value, which is exactly the statistic whose staleness made a
        // 0.4 ms query take 120 s.  Inline rather than spawned so that
        // `askl index upload` returning means the index is queryable *fast*;
        // otherwise the CLI's first query races the refresh.
        //
        // Failure is logged, never propagated: the upload is already
        // committed, and turning it into a 500 would make the client retry a
        // multi-gigabyte upload because a maintenance statement hit a lock.
        if finalized == FinalizeOutcome::Finalized {
            self.refresh_stats_after_mutation("finalize_project").await;
        }

        Ok(finalized)
    }

    /// Refresh planner statistics after a committed persistent mutation.
    /// Infallible by design — see the call sites.
    pub(crate) async fn refresh_stats_after_mutation(&self, context: &str) {
        match self.refresh_planner_stats().await {
            Ok(report) => index::db_diesel::log_report(&report, context),
            Err(e) => tracing::warn!(
                context,
                error = ?e,
                "planner statistics: refresh failed after mutation",
            ),
        }
    }

    pub async fn upload_contents(&self, batch: ContentBatch) -> Result<usize, UploadError> {
        let mut conn = self.get_upload_conn().await?;
        // See upload_symbol_chunk: committed content rows are query-visible
        // (search's content scan reads content_store directly).
        let _clear = index::db_diesel::ClearOnDrop(self.sql_cache.clone());

        let rows: Vec<NewContentStoreRow> = batch
            .contents
            .into_iter()
            .map(|entry| {
                let hash_trimmed = entry.content_hash.trim();
                if hash_trimmed.is_empty() {
                    return Err(UploadError::Invalid(
                        "content_hash is required on ObjectContent".to_string(),
                    ));
                }
                let actual_hash = hash_bytes(&entry.content);
                if actual_hash != hash_trimmed {
                    return Err(UploadError::Invalid(format!(
                        "content_hash mismatch: expected {}, got {}",
                        entry.content_hash, actual_hash
                    )));
                }
                Ok(NewContentStoreRow {
                    content_hash: entry.content_hash,
                    content: entry.content,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;

        let mut new_count = 0usize;
        for chunk in rows.chunks(MAX_INSERT_ROWS) {
            let inserted = diesel::insert_into(index_schema::content_store::table)
                .values(chunk)
                .on_conflict(index_schema::content_store::content_hash)
                .do_nothing()
                .execute(&mut conn)
                .await?;
            new_count += inserted;
        }

        Ok(new_count)
    }
}

/// Create or resume a project in a transaction.
///
/// `states_bodies` is what the header states (see
/// [`withdraw_the_claim_of_bodies`]): a new project starts from it, a resumed
/// one keeps its claim only if this header makes it too.
///
/// Returns `(project_id, resumed)`.
async fn create_project(
    conn: &mut AsyncPgConnection,
    project_name: String,
    root_path: String,
    states_bodies: bool,
    symbol_chunks_total: Option<i32>,
    object_chunks_total: Option<i32>,
) -> Result<(i32, bool), UploadError> {
    let existing: Option<(i32, UploadStatus, Option<i32>, i64)> = index_schema::projects::table
        .filter(index_schema::projects::project_name.eq(&project_name))
        .select((
            index_schema::projects::id,
            index_schema::projects::upload_status,
            index_schema::projects::symbol_chunks_total,
            index_schema::projects::root_layer_id,
        ))
        .for_update()
        .first(conn)
        .await
        .optional()?;

    if let Some((existing_id, existing_status, stored_sym_total, existing_root)) = existing {
        match existing_status {
            UploadStatus::Uploading => {
                // Validate chunk totals match so we don't silently resume a stale upload.
                if stored_sym_total != symbol_chunks_total {
                    return Err(UploadError::Invalid(format!(
                        "Project '{}' already exists with different chunk counts \
                         (stored symbol_chunks_total={:?} vs requested {:?}). \
                         Re-run with --force to replace it.",
                        project_name, stored_sym_total, symbol_chunks_total
                    )));
                }
                tracing::info!(
                    project_id = existing_id,
                    "upload_index: resuming uploading project"
                );
                if !states_bodies {
                    withdraw_the_claim_of_bodies(conn, existing_id).await?;
                }
                return Ok((existing_id, true));
            }
            UploadStatus::Failed | UploadStatus::Deleting => {
                tracing::info!(
                    project_id = existing_id,
                    status = %existing_status,
                    "upload_index: deleting zombie project"
                );
                diesel::delete(
                    index_schema::projects::table
                        .filter(index_schema::projects::id.eq(existing_id)),
                )
                .execute(conn)
                .await?;
                // The zombie's root layer follows its project (project row
                // first — its FK blocks deleting the root of a live
                // project).  The layer's ON DELETE CASCADE sweeps any of
                // the zombie's remaining data rows.
                diesel::delete(
                    index_schema::layers::table.filter(index_schema::layers::id.eq(existing_root)),
                )
                .execute(conn)
                .await?;
                // This cascade-deletes the zombie's persistent rows — a
                // persistent-index mutation like any other, so the eph
                // cache must be purged in the same transaction (the
                // invariant documented on finalize_project).  The RAM
                // cache is cleared by the ClearOnDrop guard in
                // upload_index.
                let purged = index::db_diesel::purge_eph_cache(conn).await?;
                tracing::info!(
                    project_id = existing_id,
                    purged,
                    "upload_index: purged eph cache after zombie deletion"
                );
            }
            UploadStatus::Complete => {
                return Err(UploadError::Conflict);
            }
        }
    }

    // Create the project's root layer in the same transaction, before the
    // project row (its NOT NULL FK requires the layer to exist).  Positive
    // id from the dedicated root sequence — ephemeral layers are negative —
    // via a plain insert, never the hash-upsert cache path: roots are not
    // cache entries.  The hash is 32 uniform random bytes of identity for
    // now; when project versioning lands this becomes the content/version
    // digest.  (The migration's one-shot backfill uses gen_random_uuid()
    // concatenation instead — an intentional, documented divergence.)
    let root_hash: Vec<u8> = {
        use rand::RngCore;
        let mut h = vec![0u8; 32];
        rand::thread_rng().fill_bytes(&mut h);
        h
    };
    #[derive(diesel::QueryableByName)]
    struct RootIdRow {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        id: i64,
    }
    let root_layer_id: i64 = diesel::sql_query(
        "INSERT INTO index.layers (id, parent_id, hash, kind, populated) \
         OVERRIDING SYSTEM VALUE \
         VALUES (nextval('index.root_layer_id_seq'), NULL, $1, $2, TRUE) \
         RETURNING id",
    )
    .bind::<diesel::sql_types::Binary, _>(root_hash)
    .bind::<diesel::sql_types::Text, _>(index::db_diesel::EphLayerKind::Root.as_str())
    .get_result::<RootIdRow>(conn)
    .await
    .map_err(|e| UploadError::Storage(e.to_string()))?
    .id;

    let insert_result: Result<i32, DieselError> =
        diesel::insert_into(index_schema::projects::table)
            .values(NewProject {
                project_name,
                root_path,
                upload_status: UploadStatus::Uploading,
                symbol_chunks_total,
                object_chunks_total,
                root_layer_id,
                states_bodies,
            })
            .returning(index_schema::projects::id)
            .get_result(conn)
            .await;

    match insert_result {
        Ok(id) => Ok((id, false)),
        Err(DieselError::DatabaseError(DatabaseErrorKind::UniqueViolation, _)) => {
            Err(UploadError::Conflict)
        }
        Err(e) => Err(UploadError::Storage(e.to_string())),
    }
}

/// Process all objects in one chunk: insert objects, instances, refs.
async fn do_upload_objects(
    conn: &mut AsyncPgConnection,
    project_id: i32,
    upload: UploadProject,
) -> Result<(), UploadError> {
    let root_layer_id = root_layer_of(conn, project_id).await?;
    let mut object_inserts = build_objects(project_id, root_layer_id, &upload.objects)?;
    tracing::info!(
        objects = object_inserts.len(),
        "upload_objects: built inserts"
    );

    let hash_only_hashes: Vec<String> = object_inserts
        .iter()
        .filter(|oi| oi.content.is_none() && !oi.row.content_hash.is_empty())
        .map(|oi| oi.row.content_hash.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();

    if !hash_only_hashes.is_empty() {
        let existing: Vec<String> = index_schema::content_store::table
            .filter(index_schema::content_store::content_hash.eq_any(&hash_only_hashes))
            .select(index_schema::content_store::content_hash)
            .load(conn)
            .await?;
        let existing_set: HashSet<&str> = existing.iter().map(|s| s.as_str()).collect();
        let missing: Vec<&str> = hash_only_hashes
            .iter()
            .filter(|h| !existing_set.contains(h.as_str()))
            .map(|h| h.as_str())
            .collect();
        if !missing.is_empty() {
            return Err(UploadError::Invalid(format!(
                "missing content for {} hash(es): {}",
                missing.len(),
                missing.join(", ")
            )));
        }
    }

    tracing::info!("upload_objects: inserting objects");
    let object_map = insert_objects(conn, &mut object_inserts).await?;
    tracing::info!(inserted = object_map.len(), "upload_objects: objects done");
    let instance_rows =
        build_symbol_instances(project_id, root_layer_id, &upload.objects, &object_map)?;
    tracing::info!(
        count = instance_rows.len(),
        "upload_objects: inserting instances"
    );
    insert_symbol_instances(conn, &instance_rows).await?;
    tracing::info!("upload_objects: instances done");

    let ref_rows = build_symbol_refs(project_id, root_layer_id, &upload.objects, &object_map)?;
    tracing::info!(count = ref_rows.len(), "upload_objects: inserting refs");
    insert_symbol_refs(conn, &ref_rows).await?;
    tracing::info!("upload_objects: refs done");

    let elsewhere = witness_objects_elsewhere(&ref_rows, &object_map);
    if !elsewhere.is_empty() {
        record_witness_objects_elsewhere(conn, project_id, &elsewhere).await?;
    }

    record_what_the_upload_states(conn, project_id, Observed::of(&ref_rows)).await?;
    if !instance_rows.is_empty() && !upload.states_bodies {
        withdraw_the_claim_of_bodies(conn, project_id).await?;
    }

    Ok(())
}

/// What a batch of references was seen to state: the three facts kept per
/// project (`index.projects.states_roles`, `.has_declares`, `.has_holds`).
///
/// AN OBSERVATION, NOT A CAPABILITY.  Nothing here asks what the indexer
/// could have written; it is what these rows say.  A role is one this engine
/// knows (a bit it does not know is stored and never asked for), on a row
/// that is an ordinary reference.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Observed {
    pub(super) roles: bool,
    pub(super) declares: bool,
    pub(super) holds: bool,
}

impl Observed {
    pub(super) fn of(rows: &[NewSymbolRef]) -> Self {
        use index::roles::{Relation, Roles};
        let mut seen = Observed::default();
        for row in rows {
            match Relation::from_stored(row.relation) {
                Some(Relation::Declares) => seen.declares = true,
                Some(Relation::Holds) => seen.holds = true,
                None => seen.roles |= row.roles & Roles::ALL.bits() != 0,
            }
        }
        seen
    }

    fn anything(self) -> bool {
        self.roles || self.declares || self.holds
    }
}

/// Add what a chunk was seen to state to what its project states.
///
/// In the chunk's own transaction, so the fact and the rows that make it
/// true commit together, and a chunk that is re-sent (its slot already
/// claimed) never reaches here.  Only ever sets: chunks arrive in any order
/// and each knows only its own rows, so the project's fact is the OR of
/// them.  A chunk that states nothing writes nothing -- every upload of an
/// index without roles leaves the project row alone.
async fn record_what_the_upload_states(
    conn: &mut AsyncPgConnection,
    project_id: i32,
    seen: Observed,
) -> Result<(), UploadError> {
    use diesel::IntoSql;
    use index_schema::projects::dsl as p;

    if !seen.anything() {
        return Ok(());
    }
    let said = |column_is: bool| column_is.into_sql::<diesel::sql_types::Bool>();
    diesel::update(p::projects.filter(p::id.eq(project_id)))
        .set((
            p::states_roles.eq(p::states_roles.or(said(seen.roles))),
            p::has_declares.eq(p::has_declares.or(said(seen.declares))),
            p::has_holds.eq(p::has_holds.or(said(seen.holds))),
        ))
        .execute(conn)
        .await
        .map_err(|e| UploadError::Storage(e.to_string()))?;
    Ok(())
}

/// A part of the upload that carries instances, or the header, did not state
/// its bodies, so the project does not (`index.projects.states_bodies`).
///
/// A CLAIM OF COMPLETENESS IS AN AND, NOT AN OR.  `states_bodies` says that
/// an instance without a content range has no body, of the whole project;
/// one chunk whose missing ranges mean nothing makes it false for every
/// instance.  So the header, which comes before every chunk, sets the
/// project's starting value ([`create_project`]), and each chunk with
/// instances that does not state it clears it.  Only ever clears: chunks
/// arrive in any order, and a clear commits with the chunk's rows in its
/// transaction, so the result does not depend on the order.  A chunk with
/// no instances has no missing range and says nothing either way.
async fn withdraw_the_claim_of_bodies(
    conn: &mut AsyncPgConnection,
    project_id: i32,
) -> Result<(), UploadError> {
    use index_schema::projects::dsl as p;
    diesel::update(p::projects.filter(p::id.eq(project_id)))
        .set(p::states_bodies.eq(false))
        .execute(conn)
        .await
        .map_err(|e| UploadError::Storage(e.to_string()))?;
    Ok(())
}

/// The project's root layer id — every persistent row inserted for the
/// project is tagged with it (fetched once per chunk).
async fn root_layer_of(conn: &mut AsyncPgConnection, project_id: i32) -> Result<i64, UploadError> {
    index_schema::projects::table
        .filter(index_schema::projects::id.eq(project_id))
        .select(index_schema::projects::root_layer_id)
        .first(conn)
        .await
        .map_err(|e| UploadError::Storage(e.to_string()))
}

fn resolve_object_id(map: &HashMap<i64, i32>, local_id: i64) -> Result<i32, UploadError> {
    map.get(&local_id).copied().ok_or_else(|| {
        UploadError::Invalid(format!("missing object mapping for local_id {}", local_id))
    })
}

/// Compute a globally unique symbol DB id from a project id and client-assigned local id.
///
/// Layout: `project_id as i64 << 32 | local_id`
///
/// Invariants (enforced here):
/// - `local_id` must be in `[0, 2^32)` so the two halves don't overlap.
/// - `project_id` is a positive SERIAL so the combined value is always positive and fits in i64.
fn compute_symbol_id(project_id: i32, local_id: i64) -> Result<i64, UploadError> {
    if project_id <= 0 {
        return Err(UploadError::Invalid(format!(
            "project_id {} must be positive",
            project_id
        )));
    }
    if local_id < 0 || local_id >= (1i64 << 32) {
        return Err(UploadError::Invalid(format!(
            "symbol local_id {} is out of range [0, 2^32)",
            local_id
        )));
    }
    Ok((project_id as i64) << 32 | local_id)
}

/// First global symbol ID allocated to `project_id` under the
/// [`compute_symbol_id`] layout (`project_id << 32 | local_id`):
/// it's the symbol ID with `local_id = 0`.
///
/// All of a project's symbols form a contiguous range
/// `[project_symbol_id_base(p), project_symbol_id_base(p + 1))` in
/// the B-tree — convenient for bulk delete / range-scan queries.
pub(super) fn project_symbol_id_base(project_id: i32) -> i64 {
    (project_id as i64) << 32
}

fn validate_type(value: i32, valid: &[i32], label: &str) -> Result<i32, UploadError> {
    if valid.contains(&value) {
        Ok(value)
    } else {
        Err(UploadError::Invalid(format!("invalid {} {}", label, value)))
    }
}

fn validate_symbol_type(proto_type: i32) -> Result<i32, UploadError> {
    const VALID: &[i32] = &[
        index::db_diesel::SYMBOL_TYPE_FUNCTION,
        index::db_diesel::SYMBOL_TYPE_FILE,
        index::db_diesel::SYMBOL_TYPE_MODULE,
        index::db_diesel::SYMBOL_TYPE_DIRECTORY,
        index::db_diesel::SYMBOL_TYPE_TYPE,
        index::db_diesel::SYMBOL_TYPE_DATA,
        index::db_diesel::SYMBOL_TYPE_MACRO,
        index::db_diesel::SYMBOL_TYPE_FIELD,
    ];
    validate_type(proto_type, VALID, "symbol type")
}

fn validate_instance_type(proto_type: i32) -> Result<i32, UploadError> {
    const VALID: &[i32] = &[
        index::db_diesel::INSTANCE_TYPE_DEFINITION,
        index::db_diesel::INSTANCE_TYPE_DECLARATION,
        index::db_diesel::INSTANCE_TYPE_EXPANSION,
        index::db_diesel::INSTANCE_TYPE_SENTINEL,
        index::db_diesel::INSTANCE_TYPE_CONTAINMENT,
        index::db_diesel::INSTANCE_TYPE_SOURCE,
        index::db_diesel::INSTANCE_TYPE_HEADER,
        index::db_diesel::INSTANCE_TYPE_BUILD,
        index::db_diesel::INSTANCE_TYPE_FILE,
        index::db_diesel::INSTANCE_TYPE_DOCUMENTATION,
    ];
    validate_type(proto_type, VALID, "instance type")
}

fn build_objects(
    project_id: i32,
    root_layer_id: i64,
    objects: &[UploadObject],
) -> Result<Vec<ObjectInsert>, UploadError> {
    let mut seen = HashSet::new();
    let mut inserts = Vec::new();
    for object in objects {
        if !seen.insert(object.local_id) {
            return Err(UploadError::Invalid(format!(
                "duplicate object local_id {}",
                object.local_id
            )));
        }
        let filesystem_path_raw = object.filesystem_path.trim();
        if filesystem_path_raw.is_empty() {
            return Err(UploadError::Invalid(format!(
                "filesystem_path is required for object {}",
                object.local_id
            )));
        }
        if !filesystem_path_raw.starts_with('/') {
            return Err(UploadError::Invalid(format!(
                "filesystem_path must be an absolute path for object {}",
                object.local_id
            )));
        }
        let filesystem_path = normalize_full_path(filesystem_path_raw);

        let (content, content_hash) =
            if !object.content_hash.is_empty() && object.content.is_empty() {
                (None, object.content_hash.clone())
            } else {
                let computed = hash_bytes(&object.content);
                if !object.content_hash.is_empty() && object.content_hash != computed {
                    return Err(UploadError::Invalid(format!(
                        "content_hash mismatch for object {}: client sent {} but computed {}",
                        object.local_id, object.content_hash, computed
                    )));
                }
                (Some(object.content.clone()), computed)
            };
        inserts.push(ObjectInsert {
            local_id: object.local_id,
            content,
            row: NewObject {
                project_id,
                module_path: object.module_path.clone(),
                filesystem_path,
                filetype: object.filetype.clone(),
                content_hash,
                layer: root_layer_id,
                local_id: Some(object.local_id),
            },
        });
    }
    Ok(inserts)
}

async fn insert_objects(
    conn: &mut AsyncPgConnection,
    inserts: &mut [ObjectInsert],
) -> Result<HashMap<i64, i32>, UploadError> {
    if inserts.is_empty() {
        return Ok(HashMap::new());
    }

    let mut object_map = HashMap::new();
    for chunk in inserts.chunks_mut(MAX_INSERT_ROWS) {
        let rows: Vec<NewObject> = chunk.iter().map(|entry| entry.row.clone()).collect();
        let ids: Vec<i32> = diesel::insert_into(index_schema::objects::table)
            .values(&rows)
            .on_conflict((
                index_schema::objects::project_id,
                index_schema::objects::filesystem_path,
            ))
            .do_update()
            .set((
                index_schema::objects::content_hash.eq(diesel::upsert::excluded(
                    index_schema::objects::content_hash,
                )),
                index_schema::objects::filetype
                    .eq(diesel::upsert::excluded(index_schema::objects::filetype)),
                index_schema::objects::module_path
                    .eq(diesel::upsert::excluded(index_schema::objects::module_path)),
                index_schema::objects::layer
                    .eq(diesel::upsert::excluded(index_schema::objects::layer)),
                index_schema::objects::local_id
                    .eq(diesel::upsert::excluded(index_schema::objects::local_id)),
            ))
            .returning(index_schema::objects::id)
            .get_results(conn)
            .await?;

        let mut content_store_rows = Vec::new();
        for (entry, id) in chunk.iter_mut().zip(ids.iter()) {
            object_map.insert(entry.local_id, *id);
            if let Some(content) = entry.content.take() {
                content_store_rows.push(NewContentStoreRow {
                    content_hash: entry.row.content_hash.clone(),
                    content,
                });
            }
        }

        if !content_store_rows.is_empty() {
            diesel::insert_into(index_schema::content_store::table)
                .values(&content_store_rows)
                .on_conflict(index_schema::content_store::content_hash)
                .do_nothing()
                .execute(conn)
                .await?;
        }
    }

    Ok(object_map)
}

fn build_symbols(
    project_id: i32,
    root_layer_id: i64,
    symbols: &[UploadSymbol],
) -> Result<Vec<NewSymbol>, UploadError> {
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for symbol in symbols {
        if !seen.insert(symbol.local_id) {
            return Err(UploadError::Invalid(format!(
                "duplicate symbol local_id {}",
                symbol.local_id
            )));
        }
        let id = compute_symbol_id(project_id, symbol.local_id)?;
        let symbol_type = validate_symbol_type(symbol.r#type)?;
        let symbol_scope = if symbol.scope != 0 {
            Some(symbol.scope)
        } else {
            None
        };
        let (symbol_path, leaf_name) = symbol_path_and_leaf(&symbol.name, symbol_type);
        rows.push(NewSymbol {
            id,
            name: symbol.name.clone(),
            symbol_path,
            project_id,
            symbol_type,
            symbol_scope,
            leaf_name,
            layer: root_layer_id,
            folded: symbol.folded,
        });
    }
    Ok(rows)
}

/// Convert an optional proto `Span` into an insertable range.
///
/// Presence is real here -- proto3 message fields are optional -- so an absent
/// span stays `None` rather than collapsing to an empty `0..0`, which is what
/// lets "the indexer does not know this span" be distinguished from "this span
/// is genuinely empty".
fn span_to_range(
    span: Option<&crate::proto::askl::index::Span>,
    what: &str,
) -> Result<Option<std::ops::Range<i32>>, UploadError> {
    match span {
        None => Ok(None),
        Some(s) => {
            if s.start > s.end {
                return Err(UploadError::Invalid(format!(
                    "{} span [{}, {}) is inverted",
                    what, s.start, s.end
                )));
            }
            Ok(Some(s.start..s.end))
        }
    }
}

/// Check that one object's instances really form a tree under the DFS
/// interval encoding, and that its refs sit inside it.
///
/// Containment is `parent.dfs_enter < child.dfs_enter < parent.dfs_exit`, and
/// the engine reads only the CHILD's `dfs_enter`.  That makes a malformed tree
/// invisible: a subtree that escapes its parent, a zero-width interval that
/// can hold nothing, or a whole project left at the column defaults all give
/// plausible-looking wrong answers rather than errors.  Both bugs found while
/// converting the engine had exactly that shape, which is why this runs at
/// upload instead of being assumed.
///
/// An index produced before the tree existed fails the very first check --
/// every interval is [0, 0) -- so this doubles as the guard against an
/// unnumbered project being served as an empty graph.
fn validate_object_tree(object: &UploadObject) -> Result<(), UploadError> {
    let bad = |msg: String| UploadError::Invalid(format!("object {}: {}", object.local_id, msg));

    // (enter, exit, nesting_level), outermost first.
    // Sorting by exit DESC breaks ties so a parent precedes a child starting
    // at the same number -- which the duplicate check then rejects anyway,
    // but with the message that names the real problem.
    let mut nodes: Vec<(i64, i64, i32)> = object
        .symbol_instances
        .iter()
        .map(|i| (i.dfs_enter, i.dfs_exit, i.nesting_level))
        .collect();
    nodes.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));

    let mut stack: Vec<(i64, i64)> = Vec::new(); // enter, exit
    let mut roots: Vec<(i64, i64)> = Vec::new(); // top-level intervals, disjoint and sorted
    let mut prev_enter: Option<i64> = None;
    for &(enter, exit, level) in &nodes {
        if exit <= enter {
            return Err(bad(format!(
                "instance interval [{}, {}) is empty, so it can never contain anything \
                 (an index built before the containment tree leaves every interval at [0, 0))",
                enter, exit
            )));
        }
        // Non-empty is not enough.  Query-time rows are numbered into the gap
        // above an owner's `dfs_enter`, so an owner narrower than one stride
        // cannot hold its own search matches -- they land past its `dfs_exit`
        // and silently stop being its descendants.  Numbering by stride gives
        // this for free; a new producer must not lose it.
        if exit - enter < index::db_diesel::DFS_STRIDE {
            return Err(bad(format!(
                "instance interval [{}, {}) is only {} wide; it must be at least {}, \
                 or query-time rows placed inside it are numbered outside it",
                enter,
                exit,
                exit - enter,
                index::db_diesel::DFS_STRIDE,
            )));
        }
        if prev_enter == Some(enter) {
            return Err(bad(format!(
                "two instances share dfs_enter {}; the DFS order must be total",
                enter
            )));
        }
        prev_enter = Some(enter);

        while stack.last().is_some_and(|t| t.1 <= enter) {
            stack.pop();
        }
        if let Some(&(p_enter, p_exit)) = stack.last() {
            if exit > p_exit {
                return Err(bad(format!(
                    "instance [{}, {}) escapes its parent [{}, {}); \
                     intervals must nest, never straddle",
                    enter, exit, p_enter, p_exit
                )));
            }
        }
        if level != stack.len() as i32 {
            return Err(bad(format!(
                "instance [{}, {}) has nesting_level {}, but sits {} levels deep",
                enter,
                exit,
                level,
                stack.len()
            )));
        }
        if stack.is_empty() {
            roots.push((enter, exit));
        }
        stack.push((enter, exit));
    }
    // `nodes` is laminar and sorted now, so it can answer "which instance does
    // this point sit innermost inside" for the ref checks below.
    let owner_of = |p: i64| -> Option<(i64, i64, i32)> {
        let mut best: Option<(i64, i64, i32)> = None;
        for &n in &nodes {
            if n.0 >= p {
                break; // sorted by enter; nothing further can start below p
            }
            if p < n.1 && best.is_none_or(|b| n.0 > b.0) {
                best = Some(n);
            }
        }
        best
    };

    // A ref is a point in the same order, and it has to fall inside SOME
    // instance.  Test it against the top-level intervals rather than against
    // the nearest instance below it: the nearest one may have closed before
    // the ref while an ancestor is still open, and a ref legitimately sits
    // there (`A[0,5120) > B[1024,2048)`, ref at 3000 -- inside A, after B).
    //
    // Checking the roots is exact, because the family is laminar by now: a ref
    // inside any instance is inside that instance's root, and a ref inside a
    // root is inside at least that root.  Roots are disjoint and sorted, so
    // the one candidate is the last root starting below the ref.
    for r in &object.refs {
        let idx = roots.partition_point(|(enter, _)| *enter < r.dfs_enter);
        let inside = idx > 0 && r.dfs_enter < roots[idx - 1].1;
        if !inside {
            return Err(bad(format!(
                "ref at dfs_enter {} lies outside every instance interval",
                r.dfs_enter
            )));
        }
        // Its depth has to agree with the instance its NUMBER puts it in.
        // This is also what a RELATION row rests on: it belongs to the one
        // declaration exactly one level above it (`attribution::belongs_to`),
        // and this check is what makes that declaration exist and be the
        // innermost one around the row.
        // These come from different places in a producer -- the clang indexer
        // takes an expansion-site ref's position from the macro it landed in
        // but its level from whatever scope was open -- so they can silently
        // disagree, and `nested` reads the level.
        let (o_enter, o_exit, o_level) =
            owner_of(r.dfs_enter).expect("a ref that passed the interval test has an owner");
        if r.nesting_level != o_level + 1 {
            return Err(bad(format!(
                "ref at dfs_enter {} says nesting_level {}, but its interval puts it \
                 inside [{}, {}) at level {}",
                r.dfs_enter, r.nesting_level, o_enter, o_exit, o_level
            )));
        }
    }

    Ok(())
}

fn build_symbol_instances(
    project_id: i32,
    root_layer_id: i64,
    objects: &[UploadObject],
    object_map: &HashMap<i64, i32>,
) -> Result<Vec<NewSymbolInstance>, UploadError> {
    let mut rows = Vec::new();
    for object in objects {
        let object_id = resolve_object_id(object_map, object.local_id)?;
        validate_object_tree(object)?;
        for instance in &object.symbol_instances {
            let symbol_id = compute_symbol_id(project_id, instance.symbol_local_id)?;
            let instance_type = if instance.instance_type != 0 {
                validate_instance_type(instance.instance_type)?
            } else {
                index::db_diesel::INSTANCE_TYPE_DEFINITION
            };
            let content_range = span_to_range(instance.content.as_ref(), "content")?;
            if let Some(content) = &content_range {
                if content.start < instance.start_offset || content.end > instance.end_offset {
                    return Err(UploadError::Invalid(format!(
                        "object {}: the instance of symbol {} at [{}, {}) has a content \
                         span [{}, {}) that lies outside it",
                        object.local_id,
                        instance.symbol_local_id,
                        instance.start_offset,
                        instance.end_offset,
                        content.start,
                        content.end
                    )));
                }
            }
            rows.push(NewSymbolInstance {
                symbol: symbol_id,
                object_id,
                offset_range: instance.start_offset..instance.end_offset,
                instance_type,
                layer: root_layer_id,
                nesting_level: instance.nesting_level,
                dfs_enter: instance.dfs_enter,
                dfs_exit: instance.dfs_exit,
                name_range: span_to_range(instance.name.as_ref(), "name")?,
                signature_range: span_to_range(instance.signature.as_ref(), "signature")?,
                content_range,
            });
        }
    }
    Ok(rows)
}

fn build_symbol_refs(
    project_id: i32,
    root_layer_id: i64,
    objects: &[UploadObject],
    object_map: &HashMap<i64, i32>,
) -> Result<Vec<NewSymbolRef>, UploadError> {
    let mut rows = Vec::new();
    for object in objects {
        let object_id = resolve_object_id(object_map, object.local_id)?;
        for reference in &object.refs {
            let symbol_id = compute_symbol_id(project_id, reference.to_symbol_local_id)?;
            // What the reference says is stored as the producer wrote it: a
            // bit or a relation this engine does not know is kept, and simply
            // not printed (see `index::roles`).  Only a value the columns
            // cannot hold is refused.
            let roles = i16::try_from(reference.roles).map_err(|_| {
                UploadError::Invalid(format!(
                    "reference roles {:#x} do not fit the roles column",
                    reference.roles
                ))
            })?;
            let relation = i16::try_from(reference.relation).map_err(|_| {
                UploadError::Invalid(format!(
                    "reference relation {} does not fit the relation column",
                    reference.relation
                ))
            })?;
            let witnessed = Witnessed::of(reference)?;
            rows.push(NewSymbolRef {
                to_symbol: symbol_id,
                from_object: object_id,
                from_offset_range: reference.from_offset_start..reference.from_offset_end,
                layer: root_layer_id,
                nesting_level: reference.nesting_level,
                dfs_enter: reference.dfs_enter,
                from_full_range: span_to_range(reference.full.as_ref(), "ref full")?,
                roles,
                relation,
                witness_object_local_id: witnessed.as_ref().map(|w| w.object_local_id),
                witness_range: witnessed.as_ref().map(|w| w.range.clone()),
                witness_sites: witnessed.as_ref().map(|w| w.sites),
            });
        }
    }
    Ok(rows)
}

/// WHERE A RELATION HAPPENED, as it is stored.
///
/// A relation row sits on the declaration of its source and says who is
/// related; its witness is one place in the code that made it so, and how
/// many there are (the proto's `Witness`).
///
/// THE WITNESS KEEPS THE ID THE UPLOAD GAVE ITS OBJECT.  A reference's own
/// object is always in the chunk that carries the reference, so it is stored
/// by `objects.id` through this chunk's map.  A witness's object is not: the
/// field's header and the file that assigns it are in different chunks more
/// often than not, chunks are sent concurrently and commit in any order, and
/// a chunk knows the stored id of its own objects only.  So the upload's id
/// is what is stored, every object keeps its own (`objects.local_id`), and
/// the two meet where the witness is read
/// (`index::db_diesel::Index::find_edge_occurrences`).
struct Witnessed {
    object_local_id: i64,
    range: std::ops::Range<i32>,
    sites: i32,
}

impl Witnessed {
    /// What `reference` says of where it happened; `None` when it says
    /// nothing, which is every reference and any relation with no place to
    /// name.
    ///
    /// Refused, not dropped: a witness on a row that is no relation (a
    /// reference's own span is where it happened, and nobody would read the
    /// witness), and a witness that names no place.  A producer that writes
    /// either has a mistake a silent NULL would hide.
    fn of(reference: &crate::proto::askl::index::SymbolRef) -> Result<Option<Self>, UploadError> {
        let Some(witness) = reference.witness.as_ref() else {
            return Ok(None);
        };
        let whose = || {
            format!(
                "the row to symbol {} at {}..{}",
                reference.to_symbol_local_id,
                reference.from_offset_start,
                reference.from_offset_end
            )
        };
        if reference.relation == 0 {
            return Err(UploadError::Invalid(format!(
                "{} is a reference and carries a witness: a witness says where a RELATION \
                 happened, and a reference's own span is where it happened",
                whose()
            )));
        }
        if witness.offset_start < 0 || witness.offset_end <= witness.offset_start {
            return Err(UploadError::Invalid(format!(
                "the witness of {} spans {}..{}, which is not a place in an object",
                whose(),
                witness.offset_start,
                witness.offset_end
            )));
        }
        if witness.sites == 0 {
            return Err(UploadError::Invalid(format!(
                "the witness of {} is the first of 0 sites: it is one of them, so at least 1",
                whose()
            )));
        }
        let sites = i32::try_from(witness.sites).map_err(|_| {
            UploadError::Invalid(format!(
                "the witness of {} is the first of {} sites, which does not fit the column",
                whose(),
                witness.sites
            ))
        })?;
        Ok(Some(Witnessed {
            object_local_id: witness.object_local_id,
            range: witness.offset_start..witness.offset_end,
            sites,
        }))
    }
}

/// The objects that the witnesses of these rows name and this chunk does not
/// itself carry, each once, in order.
///
/// Whether such an object exists is not known until every chunk is in; they
/// are put down to be checked at finalize
/// ([`record_witness_objects_elsewhere`]).  An object of this chunk needs no
/// check, and an upload without witnesses names nothing.
fn witness_objects_elsewhere(rows: &[NewSymbolRef], object_map: &HashMap<i64, i32>) -> Vec<i64> {
    let named: std::collections::BTreeSet<i64> = rows
        .iter()
        .filter_map(|row| row.witness_object_local_id)
        .filter(|local_id| !object_map.contains_key(local_id))
        .collect();
    named.into_iter().collect()
}

/// Put down the objects this chunk's witnesses name from another chunk, in
/// the chunk's own transaction.
///
/// The list has no key: two chunks sent at once may name the same object,
/// and a unique index would make each wait on the other's rows (and, naming
/// two objects in opposite order, deadlock).  A repeated object costs one
/// row until finalize.
async fn record_witness_objects_elsewhere(
    conn: &mut AsyncPgConnection,
    project_id: i32,
    object_local_ids: &[i64],
) -> Result<(), UploadError> {
    let rows: Vec<NewProjectWitnessObject> = object_local_ids
        .iter()
        .map(|&object_local_id| NewProjectWitnessObject {
            project_id,
            object_local_id,
        })
        .collect();
    for chunk in rows.chunks(MAX_INSERT_ROWS) {
        diesel::insert_into(index_schema::project_witness_objects::table)
            .values(chunk)
            .execute(conn)
            .await
            .map_err(|e| UploadError::Storage(e.to_string()))?;
    }
    Ok(())
}

#[derive(diesel::QueryableByName)]
struct NeverUploaded {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    objects: i64,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
    first: Option<i64>,
}

/// EVERY WITNESS NAMES AN OBJECT OF ITS UPLOAD.  With the last chunk in, the
/// objects that witnesses named from other chunks are looked up; one that
/// never arrived refuses the upload, because its witness would read as "no
/// witness" for ever and nothing would say why.  The list is emptied either
/// way it ends: no row outlives its upload (a refused one keeps its rows
/// until the project is deleted or re-sent, which cascades).
async fn check_witness_objects(
    conn: &mut AsyncPgConnection,
    project_id: i32,
) -> Result<(), UploadError> {
    let never: NeverUploaded = diesel::sql_query(
        "SELECT count(DISTINCT w.object_local_id) AS objects, \
                min(w.object_local_id) AS first \
         FROM index.project_witness_objects w \
         WHERE w.project_id = $1 \
           AND NOT EXISTS ( \
             SELECT 1 FROM index.objects o \
             WHERE o.project_id = $1 AND o.local_id = w.object_local_id \
           )",
    )
    .bind::<diesel::sql_types::Integer, _>(project_id)
    .get_result(conn)
    .await
    .map_err(|e| UploadError::Storage(e.to_string()))?;
    if let (objects @ 1.., Some(first)) = (never.objects, never.first) {
        let (what, was) = if objects == 1 {
            ("object", "was")
        } else {
            ("objects", "were")
        };
        return Err(UploadError::Invalid(format!(
            "{objects} {what} that a witness names {was} never uploaded (local_id {first}{}): \
             a witness is a place in an object of the same upload",
            if objects == 1 { "" } else { " is the first" }
        )));
    }
    diesel::delete(
        index_schema::project_witness_objects::table
            .filter(index_schema::project_witness_objects::project_id.eq(project_id)),
    )
    .execute(conn)
    .await
    .map_err(|e| UploadError::Storage(e.to_string()))?;
    Ok(())
}

async fn insert_symbol_instances(
    conn: &mut AsyncPgConnection,
    rows: &[NewSymbolInstance],
) -> Result<(), UploadError> {
    for chunk in rows.chunks(MAX_INSERT_ROWS) {
        // The conflict target must name `symbol_instances_layer_uq` exactly,
        // including its WHERE clause: Postgres infers a PARTIAL unique index
        // only from a conflict target that carries the same predicate, and
        // reports "no unique or exclusion constraint matching the ON CONFLICT
        // specification" otherwise.
        //
        // Chunk-level idempotency comes from `project_object_chunks`, not from
        // here -- `upload_object_chunk` returns early when the chunk row is
        // already present.  This target collapses duplicates WITHIN a chunk,
        // which the producer can no longer emit (two instances of one symbol
        // at one extent now differ in `dfs_enter`), so it is a backstop.  It
        // still has to name the index exactly: a mismatched target is not a
        // weaker guarantee, it is a hard error on every insert.
        //
        // It used to name (symbol, object_id, offset_range, layer), which is
        // what identified an instance before the DFS position did.  Two
        // expansions of one macro at one extent are distinct instances now,
        // so that tuple no longer identifies anything.
        diesel::insert_into(index_schema::symbol_instances::table)
            .values(chunk)
            .on_conflict((
                index_schema::symbol_instances::object_id,
                index_schema::symbol_instances::dfs_enter,
                index_schema::symbol_instances::layer,
            ))
            .filter_target(index_schema::symbol_instances::dfs_exit.ne(0))
            .do_nothing()
            .execute(conn)
            .await?;
    }
    Ok(())
}

async fn insert_symbol_refs(
    conn: &mut AsyncPgConnection,
    rows: &[NewSymbolRef],
) -> Result<(), UploadError> {
    for chunk in rows.chunks(MAX_INSERT_ROWS) {
        // The conflict target must name `symbol_refs_layer_uq` exactly, as the
        // instance insert above names its index: a mismatched target is a hard
        // error on every insert, not a weaker guarantee.
        //
        // A reference is what it names, the token that names it, and where it
        // sits.  One token read inside two declarations -- everything
        // `KHASH_INIT(x, int, my_hash)` generates calls `my_hash` on the one
        // token the caller typed -- is two references that differ only in
        // `dfs_enter`.  Without it in the target the second was silently
        // dropped here and one of the two functions called nothing.
        diesel::insert_into(index_schema::symbol_refs::table)
            .values(chunk)
            .on_conflict((
                index_schema::symbol_refs::to_symbol,
                index_schema::symbol_refs::from_object,
                index_schema::symbol_refs::from_offset_range,
                index_schema::symbol_refs::layer,
                index_schema::symbol_refs::dfs_enter,
            ))
            .do_nothing()
            .execute(conn)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::proto::askl::index::{
        Object as UploadObject, Symbol as UploadSymbol, SymbolInstance, SymbolRef,
    };

    use super::{
        build_objects, build_symbol_instances, build_symbol_refs, build_symbols, compute_symbol_id,
        resolve_object_id, validate_instance_type, validate_object_tree, validate_symbol_type,
        validate_type, witness_objects_elsewhere,
    };
    use crate::proto::askl::index::Witness;

    // --- validate_type ---

    #[test]
    fn validate_type_accepts_known() {
        assert_eq!(validate_type(2, &[1, 2, 3], "x"), Ok(2));
    }

    #[test]
    fn validate_type_rejects_unknown() {
        assert!(validate_type(99, &[1, 2, 3], "x").is_err());
    }

    #[test]
    fn validate_type_error_contains_label_and_value() {
        let err = validate_type(42, &[1], "widget type").unwrap_err();
        let msg = format!("{:?}", err);
        assert!(msg.contains("widget type") && msg.contains("42"), "{}", msg);
    }

    // --- validate_symbol_type ---

    #[test]
    fn validate_symbol_type_all_valid() {
        for t in 1..=8 {
            assert!(
                validate_symbol_type(t).is_ok(),
                "type {} should be valid",
                t
            );
        }
    }

    #[test]
    fn validate_symbol_type_zero_is_invalid() {
        assert!(validate_symbol_type(0).is_err());
    }

    #[test]
    fn validate_symbol_type_out_of_range_is_invalid() {
        assert!(validate_symbol_type(9).is_err());
    }

    // --- validate_instance_type ---

    #[test]
    fn validate_instance_type_all_valid() {
        for t in 1..=10 {
            assert!(
                validate_instance_type(t).is_ok(),
                "instance type {} should be valid",
                t
            );
        }
    }

    #[test]
    fn validate_instance_type_zero_is_invalid() {
        assert!(validate_instance_type(0).is_err());
    }

    // --- resolve_object_id / compute_symbol_id ---

    #[test]
    fn resolve_object_id_found() {
        let map = HashMap::from([(42i64, 99i32)]);
        assert_eq!(resolve_object_id(&map, 42), Ok(99));
    }

    #[test]
    fn resolve_object_id_missing_is_err() {
        assert!(resolve_object_id(&HashMap::new(), 1).is_err());
    }

    #[test]
    fn compute_symbol_id_basic() {
        assert_eq!(compute_symbol_id(1, 10), Ok((1i64 << 32) | 10));
    }

    #[test]
    fn compute_symbol_id_zero_local_id() {
        assert_eq!(compute_symbol_id(5, 0), Ok(5i64 << 32));
    }

    #[test]
    fn compute_symbol_id_max_local_id() {
        let max = (1i64 << 32) - 1;
        assert!(compute_symbol_id(1, max).is_ok());
    }

    #[test]
    fn compute_symbol_id_out_of_range_is_err() {
        assert!(compute_symbol_id(1, 1i64 << 32).is_err());
        assert!(compute_symbol_id(1, -1).is_err());
    }

    // --- build_symbols ---

    fn sym(local_id: i64, name: &str, r#type: i32, scope: i32) -> UploadSymbol {
        UploadSymbol {
            local_id,
            name: name.to_string(),
            r#type,
            scope,
            folded: false,
        }
    }

    #[test]
    fn build_symbols_carries_the_symbols_folding() {
        // Decided by the indexer, stored as given.  An indexer that never
        // sets it (proto3 default) lists everything.
        let mut generated = sym(2, "__compiletime_assert_7", 1, 0);
        generated.folded = true;
        let rows = build_symbols(100, 1000001, &[sym(1, "plain", 1, 0), generated]).unwrap();
        assert!(!rows[0].folded);
        assert!(rows[1].folded);
    }

    #[test]
    fn build_symbols_basic_fields() {
        let result = build_symbols(100, 1000001, &[sym(1, "foo::bar", 1, 0)]).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].id, (100i64 << 32) | 1);
        assert_eq!(result[0].name, "foo::bar");
        assert_eq!(result[0].project_id, 100);
        assert_eq!(result[0].symbol_type, 1);
    }

    #[test]
    fn build_symbols_zero_scope_maps_to_none() {
        let result = build_symbols(1, 1000001, &[sym(1, "x", 1, 0)]).unwrap();
        assert_eq!(result[0].symbol_scope, None);
    }

    #[test]
    fn build_symbols_nonzero_scope_maps_to_some() {
        let result = build_symbols(1, 1000001, &[sym(1, "x", 1, 2)]).unwrap();
        assert_eq!(result[0].symbol_scope, Some(2));
    }

    #[test]
    fn build_symbols_duplicate_local_id_is_err() {
        assert!(build_symbols(1, 1000001, &[sym(1, "a", 1, 0), sym(1, "b", 1, 0)]).is_err());
    }

    #[test]
    fn build_symbols_invalid_type_is_err() {
        assert!(build_symbols(1, 1000001, &[sym(1, "a", 99, 0)]).is_err());
    }

    // --- build_objects ---

    fn obj(local_id: i64, path: &str, content: &[u8], hash: &str) -> UploadObject {
        UploadObject {
            local_id,
            module_path: "mod".to_string(),
            filesystem_path: path.to_string(),
            filetype: "c".to_string(),
            content: content.to_vec(),
            content_hash: hash.to_string(),
            ..Default::default()
        }
    }

    const TEST_ROOT_LAYER_ID: i64 = 1000001;

    #[test]
    fn build_objects_inline_content_computes_hash() {
        let result =
            build_objects(1, TEST_ROOT_LAYER_ID, &[obj(1, "/a/b.c", b"hello", "")]).unwrap();
        assert!(result[0].content.is_some());
        assert!(!result[0].row.content_hash.is_empty());
    }

    #[test]
    fn build_objects_hash_only_no_inline_content() {
        let result =
            build_objects(1, TEST_ROOT_LAYER_ID, &[obj(1, "/a/b.c", b"", "deadbeef")]).unwrap();
        assert!(result[0].content.is_none());
        assert_eq!(result[0].row.content_hash, "deadbeef");
    }

    #[test]
    fn build_objects_client_hash_must_match_computed() {
        assert!(build_objects(1, TEST_ROOT_LAYER_ID, &[obj(1, "/a.c", b"real", "wrong")]).is_err());
    }

    #[test]
    fn build_objects_client_hash_matching_computed_is_ok() {
        use super::super::hash_bytes;
        let content = b"data";
        let correct_hash = hash_bytes(content);
        assert!(build_objects(
            1,
            TEST_ROOT_LAYER_ID,
            &[obj(1, "/a.c", content, &correct_hash)]
        )
        .is_ok());
    }

    #[test]
    fn build_objects_duplicate_local_id_is_err() {
        assert!(build_objects(
            1,
            TEST_ROOT_LAYER_ID,
            &[obj(1, "/a.c", b"a", ""), obj(1, "/b.c", b"b", "")]
        )
        .is_err());
    }

    #[test]
    fn build_objects_relative_path_is_err() {
        assert!(build_objects(
            1,
            TEST_ROOT_LAYER_ID,
            &[obj(1, "relative/path.c", b"x", "")]
        )
        .is_err());
    }

    #[test]
    fn build_objects_normalizes_dotdot_in_path() {
        let result =
            build_objects(1, TEST_ROOT_LAYER_ID, &[obj(1, "/a/b/../c.h", b"x", "")]).unwrap();
        assert_eq!(result[0].row.filesystem_path, "/a/c.h");
    }

    #[test]
    fn build_objects_layer_equals_root_layer_id() {
        let root_layer_id = 9999i64;
        let objects = vec![
            obj(1, "/a/b.c", b"hello", ""),
            obj(2, "/a/d.c", b"world", ""),
        ];
        let result = build_objects(1, root_layer_id, &objects).unwrap();
        assert!(
            result.iter().all(|o| o.row.layer == root_layer_id),
            "all objects must carry the root_layer_id"
        );
    }

    // --- build_symbol_instances ---

    /// A lone instance, numbered as its object's root.  `validate_object_tree`
    /// rejects the column defaults, so even a one-instance fixture has to be a
    /// well-formed tree.
    fn inst(symbol_local_id: i64, instance_type: i32, start: i32, end: i32) -> SymbolInstance {
        SymbolInstance {
            symbol_local_id,
            instance_type,
            start_offset: start,
            end_offset: end,
            dfs_enter: 0,
            dfs_exit: 1024,
            ..Default::default()
        }
    }

    #[test]
    fn build_symbol_instances_basic() {
        let object = UploadObject {
            local_id: 1,
            symbol_instances: vec![inst(10, 1, 5, 10)],
            ..Default::default()
        };
        let obj_map = HashMap::from([(1i64, 100i32)]);
        let rows = build_symbol_instances(7, 1000001, &[object], &obj_map).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].symbol, (7i64 << 32) | 10);
        assert_eq!(rows[0].object_id, 100);
        assert_eq!(rows[0].offset_range, 5..10);
        assert_eq!(rows[0].instance_type, 1);
    }

    #[test]
    fn build_symbol_instances_zero_type_defaults_to_definition() {
        let object = UploadObject {
            local_id: 1,
            symbol_instances: vec![inst(10, 0, 0, 1)],
            ..Default::default()
        };
        let obj_map = HashMap::from([(1i64, 1i32)]);
        let rows = build_symbol_instances(1, 1000001, &[object], &obj_map).unwrap();
        assert_eq!(
            rows[0].instance_type,
            index::db_diesel::INSTANCE_TYPE_DEFINITION
        );
    }

    #[test]
    fn build_symbol_instances_missing_object_is_err() {
        let object = UploadObject {
            local_id: 999,
            symbol_instances: vec![inst(1, 1, 0, 1)],
            ..Default::default()
        };
        assert!(build_symbol_instances(1, 1000001, &[object], &HashMap::new()).is_err());
    }

    #[test]
    fn build_symbol_instances_out_of_range_symbol_is_err() {
        let object = UploadObject {
            local_id: 1,
            symbol_instances: vec![inst(1i64 << 33, 1, 0, 1)],
            ..Default::default()
        };
        let obj_map = HashMap::from([(1i64, 1i32)]);
        assert!(build_symbol_instances(1, 1000001, &[object], &obj_map).is_err());
    }

    // --- build_symbol_refs ---

    fn sref(to_symbol_local_id: i64, from_start: i32, from_end: i32) -> SymbolRef {
        SymbolRef {
            to_symbol_local_id,
            from_offset_start: from_start,
            from_offset_end: from_end,
            ..Default::default()
        }
    }

    #[test]
    fn a_reference_is_stored_with_what_it_says() {
        // `n++` (WRITE|TAKE), and a row that is a relation (HOLDS).
        let object = UploadObject {
            local_id: 1,
            refs: vec![
                SymbolRef {
                    roles: 6,
                    ..sref(10, 5, 15)
                },
                SymbolRef {
                    relation: 2,
                    ..sref(11, 20, 30)
                },
                sref(12, 40, 50),
            ],
            ..Default::default()
        };
        let obj_map = HashMap::from([(1i64, 1i32)]);
        let rows = build_symbol_refs(1, 1000001, &[object], &obj_map).unwrap();
        let said: Vec<(i16, i16)> = rows.iter().map(|r| (r.roles, r.relation)).collect();
        assert_eq!(said, vec![(6, 0), (0, 2), (0, 0)]);
    }

    #[test]
    fn what_a_batch_states_is_what_its_rows_say() {
        use super::Observed;
        let rows = |refs: Vec<SymbolRef>| {
            let object = UploadObject {
                local_id: 1,
                refs,
                ..Default::default()
            };
            let map = HashMap::from([(1i64, 10i32)]);
            build_symbol_refs(1, 5, &[object], &map).unwrap()
        };
        let stating = |roles, relation| SymbolRef {
            roles,
            relation,
            ..sref(1, 0, 4)
        };
        // Nothing stated: an index from before roles, or one whose indexer
        // knows none.
        assert_eq!(
            Observed::of(&rows(vec![sref(1, 0, 4)])),
            Observed::default()
        );
        assert_eq!(Observed::of(&[]), Observed::default());
        // One reference that states a role is enough.
        assert_eq!(
            Observed::of(&rows(vec![sref(1, 0, 4), stating(4, 0)])),
            Observed {
                roles: true,
                ..Default::default()
            }
        );
        // A relation row is not a reference that states a role, whatever its
        // `roles` column holds; each relation is its own fact.
        assert_eq!(
            Observed::of(&rows(vec![stating(1, 1)])),
            Observed {
                declares: true,
                ..Default::default()
            }
        );
        assert_eq!(
            Observed::of(&rows(vec![stating(0, 2)])),
            Observed {
                holds: true,
                ..Default::default()
            }
        );
        // A bit this engine cannot be asked for states nothing it can answer.
        assert_eq!(
            Observed::of(&rows(vec![stating(64, 0)])),
            Observed::default()
        );
        // A relation this engine does not know is a reference underneath.
        assert_eq!(
            Observed::of(&rows(vec![stating(2, 9)])),
            Observed {
                roles: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn a_reference_whose_roles_cannot_be_stored_is_refused() {
        // The column is a SMALLINT.  A producer that sets a bit past it is
        // refused, not stored with the bit silently gone.
        let object = UploadObject {
            local_id: 1,
            refs: vec![SymbolRef {
                roles: 1 << 20,
                ..sref(10, 5, 15)
            }],
            ..Default::default()
        };
        let obj_map = HashMap::from([(1i64, 1i32)]);
        assert!(build_symbol_refs(1, 1000001, &[object], &obj_map).is_err());
    }

    // --- witnesses ---

    fn witness(object_local_id: i64, start: i32, end: i32, sites: u32) -> Option<Witness> {
        Some(Witness {
            object_local_id,
            offset_start: start,
            offset_end: end,
            sites,
        })
    }

    /// A `holds` row on a field's declaration, with a witness.
    fn held(to: i64, witness: Option<Witness>) -> SymbolRef {
        SymbolRef {
            relation: 2,
            witness,
            ..sref(to, 20, 30)
        }
    }

    fn refs_of(refs: Vec<SymbolRef>) -> Result<Vec<super::NewSymbolRef>, super::UploadError> {
        let object = UploadObject {
            local_id: 1,
            refs,
            ..Default::default()
        };
        build_symbol_refs(1, 1000001, &[object], &HashMap::from([(1i64, 50i32)]))
    }

    #[test]
    fn a_relation_row_is_stored_with_where_it_happened() {
        // The witness's object is kept as the id the UPLOAD gave it: it is in
        // another chunk more often than not, and this chunk knows the stored
        // id of its own objects only (here local 1 is stored as 50).
        let rows = refs_of(vec![
            held(10, witness(7, 100, 118, 3)),
            SymbolRef {
                relation: 1,
                ..held(11, witness(1, 40, 52, 1))
            },
            held(12, None),
            sref(13, 60, 70),
        ])
        .unwrap();
        let stored: Vec<_> = rows
            .iter()
            .map(|r| {
                (
                    r.witness_object_local_id,
                    r.witness_range.clone(),
                    r.witness_sites,
                )
            })
            .collect();
        assert_eq!(
            stored,
            vec![
                (Some(7), Some(100..118), Some(3)),
                (Some(1), Some(40..52), Some(1)),
                (None, None, None),
                (None, None, None),
            ]
        );
        // The row's own place is untouched: it says who is related.
        assert_eq!(rows[0].from_object, 50);
        assert_eq!(rows[0].from_offset_range, 20..30);
    }

    #[test]
    fn a_witness_on_a_reference_is_refused() {
        // A reference's own span is where it happened.  A witness there is a
        // producer's mistake, and stored it would be read by nobody.
        let err = refs_of(vec![SymbolRef {
            roles: 1,
            witness: witness(1, 40, 52, 1),
            ..sref(13, 60, 70)
        }])
        .err()
        .expect("refused");
        let message = format!("{err:?}");
        assert!(
            message.contains("a witness says where a RELATION happened"),
            "{message}"
        );
        // The same row without it is a reference like any other.
        assert!(refs_of(vec![SymbolRef {
            roles: 1,
            ..sref(13, 60, 70)
        }])
        .is_ok());
    }

    #[test]
    fn a_witness_that_names_no_place_is_refused() {
        for (bad, why) in [
            (witness(7, 100, 118, 0), "at least 1"),
            (witness(7, 118, 100, 1), "is not a place"),
            (witness(7, 100, 100, 1), "is not a place"),
            (witness(7, -4, 10, 1), "is not a place"),
            (witness(7, 100, 118, u32::MAX), "does not fit"),
        ] {
            let err = refs_of(vec![held(10, bad.clone())]).err().expect("refused");
            let message = format!("{err:?}");
            assert!(message.contains(why), "{bad:?}: {message}");
        }
        assert!(refs_of(vec![held(10, witness(7, 100, 118, 1))]).is_ok());
    }

    #[test]
    fn a_chunk_names_the_witness_objects_it_does_not_carry() {
        // This chunk carries objects 1 and 2.  Its witnesses name 1 (here),
        // 7 twice and 9 (elsewhere).
        let chunk = [
            UploadObject {
                local_id: 1,
                refs: vec![
                    held(10, witness(1, 40, 52, 1)),
                    held(11, witness(7, 100, 118, 1)),
                    held(12, witness(9, 5, 9, 2)),
                    held(13, None),
                ],
                ..Default::default()
            },
            UploadObject {
                local_id: 2,
                refs: vec![held(14, witness(7, 200, 218, 1)), sref(15, 60, 70)],
                ..Default::default()
            },
        ];
        let map = HashMap::from([(1i64, 50i32), (2i64, 51i32)]);
        let rows = build_symbol_refs(1, 1000001, &chunk, &map).unwrap();
        assert_eq!(witness_objects_elsewhere(&rows, &map), vec![7, 9]);
        // A chunk whose witnesses are all its own, or that has none, names
        // nothing: an upload without witnesses writes nothing more than before.
        let own = build_symbol_refs(
            1,
            1000001,
            &chunk[1..],
            &HashMap::from([(2i64, 51i32), (7, 52)]),
        )
        .unwrap();
        assert_eq!(
            witness_objects_elsewhere(&own, &HashMap::from([(2i64, 51i32), (7, 52)])),
            Vec::<i64>::new()
        );
    }

    #[test]
    fn an_object_keeps_the_id_the_upload_gave_it() {
        let inserts = build_objects(1, 1000001, &[obj(42, "/src/a.c", b"x", "")]).unwrap();
        assert_eq!(inserts[0].row.local_id, Some(42));
    }

    #[test]
    fn build_symbol_refs_basic() {
        let object = UploadObject {
            local_id: 1,
            refs: vec![sref(20, 3, 7)],
            ..Default::default()
        };
        let obj_map = HashMap::from([(1i64, 50i32)]);
        let rows = build_symbol_refs(3, 1000001, &[object], &obj_map).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].to_symbol, (3i64 << 32) | 20);
        assert_eq!(rows[0].from_object, 50);
        assert_eq!(rows[0].from_offset_range, 3..7);
    }

    #[test]
    fn build_symbol_refs_missing_object_is_err() {
        let object = UploadObject {
            local_id: 99,
            refs: vec![sref(1, 0, 1)],
            ..Default::default()
        };
        assert!(build_symbol_refs(1, 1000001, &[object], &HashMap::new()).is_err());
    }

    // --- spans and nesting depth ---

    #[test]
    fn build_symbol_instances_carries_spans_and_nesting() {
        let mut i = inst(10, 1, 100, 400);
        i.nesting_level = 2;
        i.dfs_enter = 2048;
        i.dfs_exit = 5120;
        i.name = Some(crate::proto::askl::index::Span {
            start: 100,
            end: 115,
        });
        i.content = Some(crate::proto::askl::index::Span {
            start: 115,
            end: 400,
        });
        // `i` sits two levels down, so it needs the two ancestors that put it
        // there -- `validate_object_tree` rejects a depth the tree cannot
        // justify.  It stays first so the assertions below still read rows[0].
        let object = UploadObject {
            local_id: 1,
            symbol_instances: vec![
                i,
                {
                    let mut root = inst(11, 1, 0, 500);
                    root.dfs_exit = 8192;
                    root
                },
                {
                    let mut mid = inst(12, 1, 50, 450);
                    mid.nesting_level = 1;
                    mid.dfs_enter = 1024;
                    mid.dfs_exit = 6144;
                    mid
                },
            ],
            ..Default::default()
        };
        let obj_map = HashMap::from([(1i64, 100i32)]);
        let rows = build_symbol_instances(7, 1000001, &[object], &obj_map).unwrap();

        assert_eq!(rows[0].nesting_level, 2);
        assert_eq!(rows[0].dfs_enter, 2048);
        assert_eq!(rows[0].dfs_exit, 5120);
        assert_eq!(rows[0].name_range, Some(100..115));
        assert_eq!(rows[0].content_range, Some(115..400));
        // Absent stays absent rather than collapsing to an empty 0..0, so
        // "unknown" and "genuinely empty" remain distinguishable.
        assert_eq!(rows[0].signature_range, None);
    }

    #[test]
    fn build_symbol_instances_defaults_depth_to_zero() {
        // An indexer that has not been updated sends no depth at all; it must
        // keep working, with everything simply at the root.
        let object = UploadObject {
            local_id: 1,
            symbol_instances: vec![inst(10, 1, 5, 10)],
            ..Default::default()
        };
        let obj_map = HashMap::from([(1i64, 100i32)]);
        let rows = build_symbol_instances(7, 1000001, &[object], &obj_map).unwrap();
        assert_eq!(rows[0].nesting_level, 0);
        assert_eq!(rows[0].name_range, None);
    }

    #[test]
    fn build_symbol_instances_rejects_inverted_span() {
        let mut i = inst(10, 1, 0, 10);
        i.name = Some(crate::proto::askl::index::Span { start: 9, end: 3 });
        let object = UploadObject {
            local_id: 1,
            symbol_instances: vec![i],
            ..Default::default()
        };
        let obj_map = HashMap::from([(1i64, 1i32)]);
        assert!(build_symbol_instances(1, 1000001, &[object], &obj_map).is_err());
    }

    /// The format puts every finer span "within [start_offset, end_offset)";
    /// a body that lies outside its instance is refused, and the message
    /// says which instance.
    #[test]
    fn a_content_span_outside_its_extent_is_refused() {
        let content = |start: i32, end: i32| {
            let mut i = inst(10, 1, 100, 400);
            i.content = Some(crate::proto::askl::index::Span { start, end });
            UploadObject {
                local_id: 3,
                symbol_instances: vec![i],
                ..Default::default()
            }
        };
        let obj_map = HashMap::from([(3i64, 1i32)]);
        let build = |start: i32, end: i32| {
            build_symbol_instances(1, 1000001, &[content(start, end)], &obj_map)
        };

        for (start, end) in [(90, 200), (300, 401), (50, 60), (400, 410)] {
            match build(start, end) {
                Err(super::UploadError::Invalid(message)) => assert_eq!(
                    message,
                    format!(
                        "object 3: the instance of symbol 10 at [100, 400) has a content \
                         span [{start}, {end}) that lies outside it"
                    )
                ),
                Ok(_) | Err(_) => panic!("[{start}, {end}) must be refused as invalid"),
            }
        }

        // The whole extent, a part of it, and an empty span at either end lie
        // within it.
        for (start, end) in [(100, 400), (120, 380), (100, 100), (400, 400)] {
            let rows = build(start, end).unwrap();
            assert_eq!(rows[0].content_range, Some(start..end));
        }
    }

    #[test]
    fn dfs_intervals_order_co_extensive_siblings() {
        // The case this encoding exists for.  PMU_FORMAT_ATTR(event, ...)
        // generates four symbols that all share ONE extent, because
        // compiler-synthesised code has no source coordinates of its own.  No
        // range predicate can say which of them owns which; the DFS interval
        // can, because siblings get disjoint intervals regardless.
        //
        //   enter exit depth
        //    1024 10240  0   PMU_FORMAT_ATTR
        //    2048  5120  1     event_show
        //    3072  4096  2       __compiletime_assert_1121
        //    6144  7168  1     format_attr_event
        let mk = |sym: i64, enter: i64, exit: i64, depth: i32| {
            let mut i = inst(sym, 1, 27763, 27805); // identical extent for all
            i.dfs_enter = enter;
            i.dfs_exit = exit;
            i.nesting_level = depth;
            i
        };
        let object = UploadObject {
            local_id: 1,
            symbol_instances: vec![
                mk(1, 1024, 10240, 0),
                mk(2, 2048, 5120, 1),
                mk(3, 3072, 4096, 2),
                mk(4, 6144, 7168, 1),
            ],
            ..Default::default()
        };
        let obj_map = HashMap::from([(1i64, 1i32)]);
        let rows = build_symbol_instances(1, 1000001, &[object], &obj_map).unwrap();

        // Every one of them really does share the same extent.
        assert!(rows.iter().all(|r| r.offset_range == (27763..27805)));

        // The descendant test, exactly as the SQL will express it.
        let contains = |p: usize, c: usize| {
            rows[c].dfs_enter > rows[p].dfs_enter && rows[c].dfs_enter < rows[p].dfs_exit
        };
        let (macro_, event_show, assert_decl, format_attr) = (0, 1, 2, 3);

        assert!(
            contains(event_show, assert_decl),
            "the assert is inside event_show"
        );
        assert!(
            !contains(format_attr, assert_decl),
            "and NOT inside its co-extensive sibling -- the whole point"
        );
        assert!(contains(macro_, event_show) && contains(macro_, format_attr));

        // Direct children add one term; `unnest` drops it.
        let direct: Vec<i64> = (0..rows.len())
            .filter(|&i| {
                contains(macro_, i) && rows[i].nesting_level == rows[macro_].nesting_level + 1
            })
            .map(|i| rows[i].dfs_enter)
            .collect();
        assert_eq!(
            direct,
            vec![2048, 6144],
            "the assert is a grandchild, not a direct child"
        );
    }

    #[test]
    fn build_symbol_refs_carries_depth_and_full_span() {
        // The printk(foo) split: the argument token sits at the caller's depth,
        // the expanded use one level deeper, under the expansion.  Same target
        // symbol, different depth -- which is what keeps them apart.
        let mut arg = sref(20, 157, 160);
        arg.nesting_level = 3;
        arg.dfs_enter = 3072;
        let mut expanded = sref(20, 150, 156);
        expanded.nesting_level = 4;
        expanded.dfs_enter = 5120;
        expanded.full = Some(crate::proto::askl::index::Span {
            start: 150,
            end: 161,
        });
        let object = UploadObject {
            local_id: 1,
            refs: vec![arg, expanded],
            ..Default::default()
        };
        let obj_map = HashMap::from([(1i64, 50i32)]);
        let rows = build_symbol_refs(3, 1000001, &[object], &obj_map).unwrap();

        assert_eq!(rows[0].nesting_level, 3);
        assert_eq!(rows[0].dfs_enter, 3072);
        assert_eq!(rows[0].from_offset_range, 157..160);
        assert_eq!(rows[0].from_full_range, None);
        assert_eq!(rows[1].nesting_level, 4);
        assert_eq!(rows[1].dfs_enter, 5120);
        assert_eq!(rows[1].from_offset_range, 150..156);
        assert_eq!(rows[1].from_full_range, Some(150..161));
    }

    #[test]
    fn build_symbol_refs_out_of_range_symbol_is_err() {
        let object = UploadObject {
            local_id: 1,
            refs: vec![sref(1i64 << 33, 0, 1)],
            ..Default::default()
        };
        let obj_map = HashMap::from([(1i64, 1i32)]);
        assert!(build_symbol_refs(1, 1000001, &[object], &obj_map).is_err());
    }

    // --- validate_object_tree ---

    /// One node of a containment tree: (enter, exit, nesting_level).
    /// Offsets are irrelevant here -- containment is the DFS interval now,
    /// not the source range.
    fn node(enter: i64, exit: i64, level: i32) -> SymbolInstance {
        SymbolInstance {
            symbol_local_id: 1,
            dfs_enter: enter,
            dfs_exit: exit,
            nesting_level: level,
            ..Default::default()
        }
    }

    fn tree(instances: Vec<SymbolInstance>) -> UploadObject {
        UploadObject {
            local_id: 1,
            symbol_instances: instances,
            ..Default::default()
        }
    }

    /// file [0,5120) > func [1024,4096) > nested [2048,3072).
    ///
    /// Widths are multiples of the persistent stride, as a real producer's
    /// are: every instance has to leave `DFS_STRIDE` of room for the
    /// query-time rows that may be slotted inside it.
    fn good_tree() -> UploadObject {
        tree(vec![
            node(0, 5120, 0),
            node(1024, 4096, 1),
            node(2048, 3072, 2),
        ])
    }

    #[test]
    fn validate_object_tree_accepts_a_well_formed_tree() {
        assert!(validate_object_tree(&good_tree()).is_ok());
    }

    #[test]
    fn validate_object_tree_accepts_siblings() {
        let object = tree(vec![
            node(0, 4096, 0),
            node(1024, 2048, 1),
            node(2048, 3072, 1),
        ]);
        assert!(validate_object_tree(&object).is_ok());
    }

    #[test]
    fn validate_object_tree_rejects_an_unnumbered_index() {
        // Every column at its default: what an index built before the
        // containment tree looks like.  Served as-is it is an empty graph
        // with no error anywhere, which is what this check exists for.
        let object = tree(vec![node(0, 0, 0), node(0, 0, 0)]);
        let err = validate_object_tree(&object).unwrap_err();
        assert!(
            format!("{err:?}").contains("can never contain anything"),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn validate_object_tree_rejects_an_escaping_subtree() {
        // The engine tests only the CHILD's dfs_enter, so a subtree that
        // starts inside its parent and ends outside is accepted at query time
        // and quietly wrong.
        let object = tree(vec![
            node(0, 4096, 0),
            node(1024, 3072, 1),
            node(2048, 3500, 2),
        ]);
        let err = validate_object_tree(&object).unwrap_err();
        assert!(
            format!("{err:?}").contains("escapes its parent"),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn validate_object_tree_rejects_a_wrong_nesting_level() {
        let mut object = good_tree();
        object.symbol_instances[2].nesting_level = 1;
        let err = validate_object_tree(&object).unwrap_err();
        assert!(
            format!("{err:?}").contains("nesting_level"),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn validate_object_tree_rejects_duplicate_dfs_enter() {
        let object = tree(vec![
            node(0, 5120, 0),
            node(1024, 3072, 1),
            node(1024, 2048, 1),
        ]);
        let err = validate_object_tree(&object).unwrap_err();
        assert!(
            format!("{err:?}").contains("share dfs_enter"),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn validate_object_tree_rejects_an_interval_too_narrow_for_query_time_rows() {
        // Non-empty but narrower than the ephemeral slot grid.  A search match
        // inside this instance would be numbered past its dfs_exit and stop
        // being its descendant -- the same silent wrongness as an empty
        // interval, which is why it is the same kind of rejection.
        let object = tree(vec![node(0, 5120, 0), node(1024, 1500, 1)]);
        let err = validate_object_tree(&object).unwrap_err();
        assert!(
            format!("{err:?}").contains("is only 476 wide"),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn validate_object_tree_rejects_a_ref_outside_every_interval() {
        let mut object = good_tree();
        object.refs = vec![SymbolRef {
            to_symbol_local_id: 1,
            dfs_enter: 0, // never numbered
            ..Default::default()
        }];
        let err = validate_object_tree(&object).unwrap_err();
        assert!(
            format!("{err:?}").contains("outside every instance interval"),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn validate_object_tree_accepts_a_ref_after_a_closed_sibling() {
        // good_tree is [0,5120) > [1024,4096) > [2048,3072).  A ref at 4000
        // comes after [2048,3072) has closed, but is still inside [1024,4096),
        // so it is valid.  Testing it against the NEAREST instance below it
        // rejects it; testing it against the top-level intervals does not.
        //
        // The clang indexer never emits this shape -- its refs sit at
        // `scope.dfs_enter + 1`, always in the scope that just opened -- so
        // only a different producer would hit it.  That is exactly why it is
        // checked here rather than assumed.
        let mut object = good_tree();
        object.refs = vec![SymbolRef {
            to_symbol_local_id: 1,
            dfs_enter: 4000,
            nesting_level: 2, // one past its owner, the level-1 instance
            ..Default::default()
        }];
        assert!(
            validate_object_tree(&object).is_ok(),
            "a ref inside an ancestor, after a closed sibling, is valid"
        );
    }

    #[test]
    fn validate_object_tree_accepts_a_ref_inside_its_scope() {
        let mut object = good_tree();
        object.refs = vec![SymbolRef {
            to_symbol_local_id: 1,
            dfs_enter: 1025,  // one past the func's dfs_enter, where Stage1 puts it
            nesting_level: 2, // and therefore one level below it
            ..Default::default()
        }];
        assert!(validate_object_tree(&object).is_ok());
    }
}

/// What [`IndexStore::finalize_project`] actually did.
///
/// `Finalized` and `AlreadyComplete` are both success for the caller — the
/// HTTP layer maps both to 200 — but only the former changed the database,
/// which is what the statistics refresh keys on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinalizeOutcome {
    /// Uploading -> Complete: rows are now visible, statistics are stale.
    Finalized,
    /// Already Complete; nothing changed.
    AlreadyComplete,
    /// No such project.
    NotFound,
}
