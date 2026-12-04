//! Ephemeral layers as a whole: kinds, shard identities, the partitioned
//! N-way caching over a chain, and their lifecycle (count, purge, delete).

use super::*;

/// Boxed future used by [`Index::with_eph_layer`]'s callback so the closure
/// can borrow from the `EphTransaction` across `await` points.
pub type EphScopedFut<'b, R> = Pin<Box<dyn Future<Output = Result<R>> + 'b>>;

/// WHICH RULE PLACED A CACHED LAYER'S ROWS.  A layer is cached with its rows
/// already placed, so the rule is part of what the layer holds, and this is
/// folded into every layer cache key.  Change `PLACED_IN_LATERAL`, change
/// this: layers placed by the old rule then never hit again and age out,
/// where they would otherwise keep answering by it until the next upload.
const PLACEMENT_RULE: &[u8] = b"placed-in:text-agrees-with-tree";

/// WHAT THE QUERY LANGUAGE MEANT WHEN A LAYER WAS CACHED: the salt.  A
/// layer's key is made of the inputs of the verb that built it, and a unit
/// that changes what a query means can leave those inputs as they were while
/// what the rows stand for moves.  So every such unit changes this, and the
/// layers cached by the engine before it never hit again and age out (no data
/// is migrated, no cache is purged).  It is folded into every layer cache key
/// beside [`PLACEMENT_RULE`].  Named after the last unit that changed it.
const LANGUAGE: &[u8] =
    b"language:c5-each-top-level-statement-is-answered-whole-before-the-next-starts";

/// Drop every non-canary ephemeral layer.  Run this on a connection that
/// is already inside the write transaction that mutated the persistent
/// index, so the cache purge and the mutation commit (or roll back)
/// atomically together.
///
/// `ON DELETE CASCADE` on the `layer` FK cleans up dependent
/// `symbols`, `symbol_instances`, and `symbol_refs` rows.
///
/// Call this any time `index.objects` / `index.symbols` /
/// `index.symbol_*` gain or lose persistent rows; otherwise
/// input-only-keyed lookups (`loc(path, line)`, `layer { … }`) will
/// keep returning rows derived from the pre-mutation state of the
/// index.
///
/// ## Why the LOCK TABLE
///
/// Layer cache entries are keyed on inputs only, so a stale entry can
/// never be evicted by a key change — the purge is the only invalidation.
/// Under READ COMMITTED a plain DELETE cannot see an *in-flight* layer
/// transaction's uncommitted `layers` row: the layer would commit
/// AFTER the purge with content computed from pre-mutation data and then
/// be served forever.  `LOCK TABLE … IN EXCLUSIVE MODE` closes the race
/// in both directions: the lock request queues behind every open layer
/// transaction's `ROW EXCLUSIVE` (their upsert), so in-flight populates
/// commit first and their rows become visible to the DELETE; and new
/// layer creations block at `create_eph_layer`'s INSERT until the purging
/// transaction commits, so post-purge populates read only post-mutation
/// data.  Reads (`SELECT`) are unaffected.  No deadlock cycle: layer
/// transactions only ever lock `layers` rows and their own batch
/// tables, never `projects`, so lock ordering is one-directional.
pub async fn purge_eph_cache(conn: &mut AsyncPgConnection) -> Result<usize, diesel::result::Error> {
    use crate::schema_diesel::layers;
    use diesel_async::RunQueryDsl;
    diesel::sql_query("LOCK TABLE index.layers IN EXCLUSIVE MODE")
        .execute(&mut *conn)
        .await?;
    diesel::delete(
        layers::table.filter(layers::kind.ne_all(EphLayerKind::PROTECTED.map(|k| k.as_str()))),
    )
    .execute(conn)
    .await
}

/// Build the doomed-closure DELETE for targeted eph-layer garbage
/// collection (`purge_old_eph_layers`, `delete_eph_layer`).  `seed_where`
/// selects the initially-doomed rows and is the only difference between the
/// two variants ($1 is the caller's bind).
///
/// ## Why the closure, not just FK cascades
///
/// `symbol_instances.symbol` / `symbol_refs.to_symbol` cascade to
/// `symbols.id`, and layers reference symbols ACROSS layer boundaries by
/// design (a selection shard's rows point into upstream layers).  A plain
/// `DELETE FROM layers WHERE <seed>` therefore cascade-deletes rows out
/// of OTHER still-cached layers while leaving their `layers` rows
/// `populated = true` — hollow entries whose keys never change, served as
/// valid cache hits with silently missing results.  The recursive CTE
/// computes, BEFORE anything cascades, every layer transitively reachable
/// from the seed through four dependency edges — instance→symbol references,
/// ref→symbol references, chain parentage (`parent_id`), and shard coupling
/// (`root_shard_id`) — and deletes the whole closure atomically.  A layer is
/// either fully alive or gone; hollow-but-populated is unconstructible
/// through GC.  (Postgres allows one recursive self-reference, hence the
/// edge-list UNION inside a single recursive term.)
///
/// Root layers and the canary are never garbage: both are excluded from the
/// seed, the data-row edges are restricted to the negative (ephemeral) id
/// space so a root can never appear as a dependent, and the final DELETE
/// excludes them again as defense in depth — a root's death would cascade a
/// project's whole persistent index away.  (The `projects.root_layer_id` FK
/// additionally hard-blocks deleting a live project's root.)
fn doomed_closure_delete_sql(seed_where: &str) -> String {
    format!(
        "WITH RECURSIVE doomed AS ( \
             SELECT id FROM index.layers \
             WHERE ({seed}) AND kind NOT IN ({protected}) \
           UNION \
             SELECT e.dependent FROM ( \
                 SELECT si.layer AS dependent, s.layer AS needed \
                   FROM index.symbol_instances si \
                   JOIN index.symbols s ON si.symbol = s.id \
                  WHERE si.layer < 0 AND s.layer < 0 \
                    AND si.layer <> s.layer \
               UNION ALL \
                 SELECT sr.layer, s.layer \
                   FROM index.symbol_refs sr \
                   JOIN index.symbols s ON sr.to_symbol = s.id \
                  WHERE sr.layer < 0 AND s.layer < 0 \
                    AND sr.layer <> s.layer \
               UNION ALL \
                 SELECT id, parent_id FROM index.layers \
                  WHERE parent_id IS NOT NULL \
               UNION ALL \
                 SELECT id, root_shard_id FROM index.layers \
                  WHERE root_shard_id IS NOT NULL \
             ) e JOIN doomed d ON e.needed = d.id \
         ) \
         DELETE FROM index.layers \
         WHERE id IN (SELECT id FROM doomed) \
           AND kind NOT IN ({protected})",
        seed = seed_where,
        protected = EphLayerKind::protected_sql_list(),
    )
}

/// The kind stored in the `layers.kind` column.
///
/// Coarse by design: a layer's kind records only what drives behaviour —
/// whether GC may touch it — not which verb produced it. The producing verb
/// lives in the layer's hash (each verb folds its own domain tag) and the
/// layer's role lives in `parent_id` + the executor's `ShardRole`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EphLayerKind {
    /// The leak-detection sentinel layer.  Never created at runtime; inserted
    /// once by migration and preserved across `purge_eph_cache` /
    /// `purge_old_eph_layers`.  Loaded by `kind='canary'`.
    Canary,
    /// Any query-time ephemeral cache layer — a root shard, a `layer { … }`
    /// block, a composite, a selection shard, or a layer shard.  All are
    /// GC-able; none of these are distinguished by kind (their identity and
    /// role live in the hash, `parent_id`, and `ShardRole`).
    Ephemeral,
    /// A project's root layer: the persistent index data itself.  One per
    /// project via `projects.root_layer_id`, created with the project — never
    /// through the hash-upsert cache path, never garbage-collected.
    Root,
}

impl EphLayerKind {
    /// Layer kinds that garbage collection must NEVER touch: the canary
    /// sentinel and project root layers (a root's death would cascade a
    /// project's whole persistent index away).  Single source for every
    /// purge/TTL/closure exclusion — a future protected kind is added here
    /// and nowhere else.
    pub const PROTECTED: [EphLayerKind; 2] = [EphLayerKind::Canary, EphLayerKind::Root];

    /// The protected kinds as a SQL list literal for `kind NOT IN (...)`
    /// exclusions in raw queries (values come from [`Self::as_str`], not
    /// user input).
    pub(crate) fn protected_sql_list() -> String {
        Self::PROTECTED
            .iter()
            .map(|k| format!("'{}'", k.as_str()))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// String form stored in `layers.kind`.  NOT folded into any cache hash:
    /// each verb folds its own explicit domain tag in its `layer_spec`, so the
    /// kind can stay coarse without weakening key disjointness.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Canary => "canary",
            Self::Ephemeral => "ephemeral",
            Self::Root => "root",
        }
    }
}

impl std::fmt::Display for EphLayerKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Identity of a materialized root shard, handed to a selection shard's
/// populate closure by [`Index::with_partitioned_layers`].  Unused today;
/// future mask/tombstone rows will need to reference the root shard they
/// mask.  Note the two fields age differently: `hash` is stable across TTL
/// purge + recreate of the root shard's row, `layer_id` is not.
#[derive(Debug, Clone, Copy)]
pub struct RootShardRef {
    pub layer_id: i64,
    pub hash: [u8; 32],
}

/// Outcome of materializing one `layers` row through the cache gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerOutcome {
    pub layer_id: i64,
    /// `true` iff this call created (and populated) the row; `false` on a
    /// cache hit.
    pub created: bool,
    /// The row's persisted `truncated` flag (fresh on miss, the original
    /// creator's value on hit).
    pub truncated: bool,
}

/// Which shard of a root's cache entry a [`MaterialisedLayer`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShardRole {
    /// Root shard: the root-parented shard of a partitioned entry — keyed on
    /// (root identity, verb inputs), reused under any upstream eph context.
    Root,
    /// Selection shard: the eph-chained delta shard of a partitioned entry;
    /// ordered last within its root, so it is what downstream verbs chain on.
    Selection,
    /// Layer shard `V(L_j)`: a content verb's contribution restricted to ONE
    /// ephemeral content layer, keyed `layer_shard_hash(L_j, input_hash,
    /// extra)` and parented on `L_j` (its lifetime tracks the layer it
    /// shards).  Additive to the root and selection shards; zero of these
    /// exist until an ephemeral layer carries content.
    Layer,
}

/// One layer materialised by [`Index::with_partitioned_layers`], in the
/// exact order the executor records them (and concatenates them into its
/// tree's materialisation): roots ascending; within a root, the root shard
/// first, then
/// zero or more N-way layer shards (`ShardRole::Layer`, one per visible eph
/// content layer, none until eph content exists), then the selection shard
/// LAST — which exists iff that root's upstream (pre-tree) chain was
/// non-empty (a chain-topology rule, not an overlay-emptiness shortcut:
/// under a non-empty chain the selection shard's row is always materialized,
/// even when its populate inserts zero rows).  The selection shard is last so
/// a command's final layer per root — and with it the tree tip, which is the
/// LAST command's final layer — is always a selection shard (or a root shard
/// under first-materialisation elision), never a nondeterministically-ordered
/// layer
/// shard — keeping downstream `selection_shard_hash` keys stable when layer
/// shards churn.
#[derive(Debug, Clone, Copy)]
pub struct MaterialisedLayer {
    /// The root whose chain this layer joins.
    pub root_id: i64,
    pub role: ShardRole,
    pub outcome: LayerOutcome,
}

/// Cache key of a selection shard: parent chain identity + root shard
/// identity + the verb's own selection-shard inputs (`extra`).
///
/// `extra` is whatever the selection shard's populate reads BEYOND the chain
/// and the root shard — empty for verbs whose delta is fully determined by
/// (parent, root shard) (search, loc), a hash of the eph-referencing ops for
/// `layer { … }` blocks.  Without it, two blocks sharing root-shard content
/// under the same chain but differing in their eph-referencing ops would
/// collide on the selection-shard key.  Length-prefixed to keep the encoding
/// injective.
///
/// Folds the parent layer *id*, not its hash — consistent with how verbs
/// chain today (`hash.update(eph.last())`); ids are stable for the lifetime
/// of the row, which is exactly the lifetime of the cache entry.  The domain
/// tag keeps selection-shard hashes disjoint from every verb-computed hash.
pub fn selection_shard_hash(parent_id: i64, input_hash: &[u8; 32], extra: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"selection-shard-v1");
    h.update(PLACEMENT_RULE);
    h.update(LANGUAGE);
    h.update(parent_id.to_le_bytes());
    h.update(input_hash);
    h.update((extra.len() as u64).to_le_bytes());
    h.update(extra);
    h.finalize().into()
}

/// Cache key of an N-way layer shard `V(L_j)`: the sharded layer's id folded
/// with the (already root-salted) root-shard identity.  Unlike
/// [`selection_shard_hash`] (which folds the runtime chain tip `tip`,
/// so the fused delta is bound to one chain), this folds only `layer_id` — so
/// for a single content verb the layer-shard key is a function of
/// `(L_j, verb inputs)`, is reused by ANY chain containing `L_j`, and adding a
/// new tip re-materialises only the tip's layer shards.  It deliberately
/// carries **no** extra key material: a content scan reads nothing beyond its
/// layer and its own inputs, so folding a selection shard's `extra` here would
/// only fragment the cache (the source of an earlier over-keying bug).  Caveat
/// for composites: the `input_hash` passed in is the *composite* input hash,
/// which folds every part's inputs — so a `search() layer{}` statement's layer
/// shards key on the whole statement, i.e. reuse across composites is
/// conservative; standalone verbs are keyed tightly.  Its own domain tag keeps
/// layer-shard keys disjoint from selection-shard and verb-computed hashes;
/// old keys age out via TTL (no purge on upgrade).
pub fn layer_shard_hash(layer_id: i64, input_hash: &[u8; 32]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"layer-shard-v1");
    h.update(PLACEMENT_RULE);
    h.update(LANGUAGE);
    h.update(layer_id.to_le_bytes());
    h.update(input_hash);
    h.finalize().into()
}

/// Fold ONE root layer's identity hash into a verb's input hash: the cache
/// key of that root's root shard under per-root materialisation.  Identical
/// verb inputs against different roots key different root shards, and — the
/// headline property — a root's shard key is independent of which other
/// roots are co-visible, so cached root shards are reused across visibility
/// sets.  The domain tag makes all keys disjoint from the pre-per-root
/// multi-root fold, so no cache purge is needed on upgrade: stale rows
/// simply never hit again and age out via TTL.
///
/// Invariant preserved: the result is a function of (root identity, verb
/// inputs) only — never ephemeral chain state.
pub fn root_shard_hash(root: &super::selection::RootLayer, input_hash: &[u8; 32]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"root-shard-v1");
    h.update(PLACEMENT_RULE);
    h.update(LANGUAGE);
    h.update((root.hash.len() as u64).to_le_bytes());
    h.update(&root.hash);
    h.update(input_hash);
    h.finalize().into()
}

/// Metadata of one `layers` row, as read by [`Index::eph_layer_meta`].
/// Exposes the cache-state flags (`populated`, `truncated`) so tests can
/// assert them directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EphLayerMeta {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub kind: String,
    pub populated: bool,
    pub truncated: bool,
}

impl Index {
    /// The ephemeral *content* layers visible in this request that carry
    /// `objects` rows, grouped by project.  This is the N-way shard set: the
    /// logical content layers (root is the always-present root shard, handled
    /// separately), NOT the derived layer shards — layer shards hold
    /// instances, never `objects`, so they are visible-for-read but never
    /// re-sharded, which is what keeps the shard set from growing
    /// multiplicatively.  Filters `layer < 0` (ephemeral) and groups by
    /// project so each root shards only over its own content.  Returns `{}`
    /// today (no eph layer carries content) ⇒ zero layer shards ⇒ production
    /// byte-identical.
    async fn eph_content_layers_grouped(
        &self,
        visible: &[i64],
    ) -> Result<std::collections::HashMap<i32, Vec<i64>>> {
        use crate::schema_diesel::objects;
        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;
        // ORDER BY makes the per-project layer order deterministic (SELECT
        // DISTINCT alone does not), so the resulting layer-shard
        // materialisation and activation-trace order are stable across runs.
        let query = objects::table
            .filter(objects::layer.eq_any(visible))
            .filter(objects::layer.lt(0))
            .select((objects::project_id, objects::layer))
            .distinct()
            .order((objects::project_id.asc(), objects::layer.asc()));
        let rows = super::sql_trace::record(SqlPath::DirectLoad, &query)
            .time(query.load::<(i32, i64)>(&mut *connection))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to enumerate eph content layers: {}", e))?;
        let mut grouped: std::collections::HashMap<i32, Vec<i64>> =
            std::collections::HashMap::new();
        for (project_id, layer) in rows {
            grouped.entry(project_id).or_default().push(layer);
        }
        Ok(grouped)
    }

    /// Materialize a verb's partitioned cache entries, ONE PER VISIBLE ROOT:
    /// for each root, a *root shard* parented on the root, keyed on
    /// `root_shard_hash(root, input_hash)` and holding only that project's
    /// rows (unmasked — masks are composed at read time, never applied here)
    /// plus, iff that root's chain is non-empty, a *selection shard* chained
    /// on the root's `tip` holding the eph-derived delta.  `eph` is the
    /// executor's PRE-TREE snapshot, so selection shards parent on the
    /// previous top-level statement's tip — commands of one tree never chain
    /// on each other.  The selection shard is always materialized under a
    /// non-empty chain — even with zero rows — so downstream chaining keys
    /// stay deterministic.  Results are sorted by root id, so activation
    /// traces are deterministic.
    ///
    /// Root-parenting the root shard means a project's cached chains die with
    /// its root (`parent_id ON DELETE CASCADE` + the doomed-closure parent
    /// edge); a root shard's parent is a pure function of its hash, since the
    /// hash folds the root's identity.
    ///
    /// Each layer runs the full 2-PC populated protocol via
    /// [`Index::with_eph_layer`].  A failure after some layers commit leaves
    /// valid, reusable entries — benign.
    ///
    /// Accepted limitation (single-user tool, mirrors the torn-read note on
    /// [`Index::cached_load_partitioned`]): per-root layers commit in
    /// SEPARATE transactions at different instants, so a purge racing this
    /// statement can delete an earlier root's just-committed root shard
    /// before a later root's is created — the statement then reads a silently
    /// PARTIAL, mixed-epoch union (the dead layer contributes zero rows).
    /// The epoch check prevents such reads from being cached, not from
    /// being returned once.  Because populate closures run the
    /// expensive queries themselves, the work happens while each layer's row
    /// lock is held: concurrent identical requests serialize per (root,
    /// hash) and the losers get cache hits instead of duplicating the
    /// computation.
    pub async fn with_partitioned_layers<'s, FR, FS, FL>(
        &'s self,
        eph: &'s EphContext,
        input_hash: &[u8; 32],
        selection_extra: &[u8],
        root_shard_populate: FR,
        selection_shard_populate: FS,
        layer_shard_populate: Option<FL>,
    ) -> Result<Vec<MaterialisedLayer>>
    where
        FR: for<'b> Fn(&'b mut EphTransaction<'s>, &'b RootLayer) -> EphScopedFut<'b, bool>,
        FS: for<'b> Fn(
            &'b mut EphTransaction<'s>,
            &'b RootLayer,
            RootShardRef,
        ) -> EphScopedFut<'b, bool>,
        FL: for<'b> Fn(
            &'b mut EphTransaction<'s>,
            &'b RootLayer,
            i64,
            RootShardRef,
        ) -> EphScopedFut<'b, bool>,
    {
        use futures::stream::StreamExt;

        // Roots materialise CONCURRENTLY: their chains, cache rows, and row
        // locks are disjoint, and each per-root task holds at most one pool
        // connection at a time (the root shard commits and returns its
        // connection before the selection shard's checkout), so a bounded
        // fan-out cannot
        // deadlock against the pool — it just queues.  Keep the bound
        // comfortably under the bb8 pool size (default 10).  Works on a
        // LocalSet with !Send futures: nothing is spawned, the stream polls
        // in place.
        const ROOT_FANOUT: usize = 4;

        // Shared by reference across the per-root futures (`Fn` closures).
        let root_shard_populate = &root_shard_populate;
        let selection_shard_populate = &selection_shard_populate;
        let layer_shard_populate = layer_shard_populate.as_ref();

        // N-way shard set, computed ONCE (a function of the visible set, not
        // the root): the eph content layers grouped by project.  Skipped
        // entirely when the verb exposes no layer-shard scan (`layer { … }`) or
        // when there is no eph chain at all — with only root layers visible
        // the set is necessarily empty (roots are positive), so a bare
        // `search()` does zero extra work and stays byte-identical.
        let content_by_project = if layer_shard_populate.is_some() && eph.has_chain() {
            self.eph_content_layers_grouped(&eph.visible_ids()).await?
        } else {
            std::collections::HashMap::new()
        };
        let content_by_project = &content_by_project;

        let results = futures::stream::iter(eph.roots())
            .map(|root| async move {
                let root_shard_key = root_shard_hash(root, input_hash);

                let root_shard = self
                    .with_eph_layer(
                        Some(root.id),
                        None,
                        &root_shard_key,
                        EphLayerKind::Ephemeral,
                        |txn| root_shard_populate(txn, root),
                    )
                    .await?;

                // `root_shard_id` couples a delta layer's lifetime to its
                // root shard
                // (ON DELETE CASCADE): the root shard is always the older
                // half, so when it ages out the delta — whose key folds the
                // stable root-shard *hash*, not the id — can no longer hit
                // against a recreated root shard of a different incarnation.
                // Shared by the selection shard and every layer shard.
                let root_shard_ref = RootShardRef {
                    layer_id: root_shard.layer_id,
                    hash: root_shard_key,
                };

                let selection_shard = match eph.tip(root.id) {
                    None => None,
                    Some(parent) => {
                        let sel_hash =
                            selection_shard_hash(parent, &root_shard_key, selection_extra);
                        Some(
                            self.with_eph_layer(
                                Some(parent),
                                Some(root_shard.layer_id),
                                &sel_hash,
                                EphLayerKind::Ephemeral,
                                |txn| selection_shard_populate(txn, root, root_shard_ref),
                            )
                            .await?,
                        )
                    }
                };

                // N-way layer shards (additive to the root and selection
                // shards).  One layer shard per visible eph content layer for
                // THIS root's project, keyed `layer_shard_hash(L_j, …)` and
                // parented on the layer it shards (so it dies with `L_j`).
                // The layer is already committed (it is an earlier
                // materialisation's content), so no intra-statement ordering
                // constraint applies.  Empty content set ⇒ no layer shards.
                let mut layer_shards = Vec::new();
                if let Some(layer_populate) = layer_shard_populate {
                    if let Some(layer_ids) = content_by_project.get(&root.project_id) {
                        for &lj in layer_ids {
                            let shard_hash = layer_shard_hash(lj, &root_shard_key);
                            let layer_shard = self
                                .with_eph_layer(
                                    Some(lj),
                                    Some(root_shard.layer_id),
                                    &shard_hash,
                                    EphLayerKind::Ephemeral,
                                    |txn| layer_populate(txn, root, lj, root_shard_ref),
                                )
                                .await?;
                            layer_shards.push(layer_shard);
                        }
                    }
                }

                // Order within a root: root shard → layer shards → selection
                // shard.  The (empty) selection shard goes LAST so IT — not a
                // nondeterministically-ordered layer shard — is the root's
                // `tip`, keeping downstream `selection_shard_hash` keys
                // stable and layer-shard-order-independent.  Layer shards stay
                // visible in the chain (their content is read), just never the
                // tip.
                let mut layers = Vec::with_capacity(2 + layer_shards.len());
                layers.push(MaterialisedLayer {
                    root_id: root.id,
                    role: ShardRole::Root,
                    outcome: root_shard,
                });
                for outcome in layer_shards {
                    layers.push(MaterialisedLayer {
                        root_id: root.id,
                        role: ShardRole::Layer,
                        outcome,
                    });
                }
                if let Some(outcome) = selection_shard {
                    layers.push(MaterialisedLayer {
                        root_id: root.id,
                        role: ShardRole::Selection,
                        outcome,
                    });
                }
                Ok::<_, anyhow::Error>(layers)
            })
            .buffer_unordered(ROOT_FANOUT)
            // Run EVERY per-root future to completion before propagating an
            // error — never cancel siblings.  A cancelled future would drop
            // its EphTransaction mid-populate, and Drop cannot ROLLBACK: the
            // abandoned connection would sit idle-in-transaction holding its
            // layer's row lock (blocking identical retries on the hash
            // upsert and any purge's LOCK TABLE) until pool recycling.
            // Letting each root finish means every transaction reaches its
            // own commit or explicit rollback; roots that committed before a
            // sibling's error remain valid, reusable cache entries.
            .collect::<Vec<Result<Vec<MaterialisedLayer>>>>()
            .await;

        let mut groups = results.into_iter().collect::<Result<Vec<_>>>()?;

        // Deterministic result (and therefore activation-trace) order
        // regardless of completion order: roots ascending, and within a root
        // root shard → layer shards → selection shard (by construction of each
        // group;
        // the stable sort preserves that intra-group order).
        groups.sort_by_key(|g| g.get(0).map(|l| l.root_id));
        Ok(groups.into_iter().flatten().collect())
    }

    /// Get all instance IDs belonging to any of the given ephemeral layers.
    /// Union read across a root shard + selection shard pair — the point
    /// where the halves of a partitioned entry compose (and where future mask
    /// rows will subtract).
    pub async fn get_eph_instance_ids_for_layers(&self, layer_ids: &[i64]) -> Result<Vec<i64>> {
        use crate::schema_diesel::symbol_instances;

        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let query = symbol_instances::table
            .filter(symbol_instances::layer.eq_any(layer_ids))
            .select(symbol_instances::id);
        let ids = super::sql_trace::record(SqlPath::DirectLoad, &query)
            .time(query.load::<i64>(&mut *connection))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get eph instance IDs: {}", e))?;

        Ok(ids)
    }

    /// Get all instance IDs belonging to a given ephemeral layer.
    /// Delegates to the plural variant so there is exactly one read path
    /// (and one future mask-composition point).
    pub async fn get_eph_instance_ids_for_layer(&self, layer_id: i64) -> Result<Vec<i64>> {
        self.get_eph_instance_ids_for_layers(&[layer_id]).await
    }

    /// Get the ephemeral layer ID(s) for a given instance ID.
    pub async fn get_eph_layer_for_instance(&self, instance_id: i64) -> Result<Vec<i64>> {
        use crate::schema_diesel::symbol_instances;

        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let layers = symbol_instances::table
            .filter(symbol_instances::id.eq(instance_id))
            // Ephemeral layers only (negative id space) — a root-layer row
            // has no "eph layer" in the sense this accessor serves.
            .filter(symbol_instances::layer.lt(0))
            .select(symbol_instances::layer)
            .load::<i64>(&mut *connection)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get eph layer for instance: {}", e))?;

        Ok(layers)
    }

    /// Count the non-canary ephemeral layers currently in the table.
    /// Used by tests that verify cache reuse (a query that hits the
    /// cache should leave this count unchanged).  The canary is
    /// excluded so the count reflects only request-driven layers.
    pub async fn eph_layer_count(&self) -> Result<i64> {
        use crate::schema_diesel::layers;
        use diesel::dsl::count_star;
        use diesel_async::RunQueryDsl;
        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;
        layers::table
            .filter(layers::kind.ne_all(EphLayerKind::PROTECTED.map(|k| k.as_str())))
            .select(count_star())
            .get_result::<i64>(&mut *connection)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to count eph layers: {}", e))
    }

    /// Read the metadata row of a single ephemeral layer.  Used by tests to
    /// assert cache state directly (populated / truncated flags, kind,
    /// parent chaining) instead of inferring it from query results.
    pub async fn eph_layer_meta(&self, layer_id: i64) -> Result<EphLayerMeta> {
        use crate::schema_diesel::layers;
        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let (id, parent_id, kind, populated, truncated) = layers::table
            .filter(layers::id.eq(layer_id))
            .select((
                layers::id,
                layers::parent_id,
                layers::kind,
                layers::populated,
                layers::truncated,
            ))
            .get_result::<(i64, Option<i64>, String, bool, bool)>(&mut *connection)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to read eph layer meta: {}", e))?;

        Ok(EphLayerMeta {
            id,
            parent_id,
            kind,
            populated,
            truncated,
        })
    }

    /// Count the symbol and instance rows belonging to a given ephemeral
    /// layer.  Used by tests to prove a cache hit did not re-populate the
    /// layer (counts must be identical before and after the repeat call).
    pub async fn count_eph_rows_for_layer(&self, layer_id: i64) -> Result<(i64, i64)> {
        use crate::schema_diesel::{symbol_instances, symbols};
        use diesel::dsl::count_star;
        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let symbol_count = symbols::table
            .filter(symbols::layer.eq(layer_id))
            .select(count_star())
            .get_result::<i64>(&mut *connection)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to count eph symbols for layer: {}", e))?;

        let instance_count = symbol_instances::table
            .filter(symbol_instances::layer.eq(layer_id))
            .select(count_star())
            .get_result::<i64>(&mut *connection)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to count eph instances for layer: {}", e))?;

        Ok((symbol_count, instance_count))
    }

    /// Delete ephemeral layers older than the given duration, together with
    /// their full dependent closure.  See [`doomed_closure_delete_sql`] for
    /// why deleting the closure (rather than relying on FK cascades alone)
    /// is a cache-correctness requirement, not an optimization.
    pub async fn purge_old_eph_layers(&self, older_than: Duration) -> Result<u64> {
        use diesel::sql_types::BigInt;
        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let interval_secs = older_than.as_secs() as i64;
        let result = diesel::sql_query(doomed_closure_delete_sql(
            "last_used < now() - make_interval(secs => $1)",
        ))
        .bind::<BigInt, _>(interval_secs)
        .execute(&mut *connection)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to purge old eph layers: {}", e))?;

        Ok(result as u64)
    }

    /// Delete a single ephemeral layer by ID, together with its full
    /// dependent closure (layers whose rows reference this layer's symbols,
    /// transitively).  See [`doomed_closure_delete_sql`].
    pub async fn delete_eph_layer(&self, layer_id: i64) -> Result<()> {
        use diesel::sql_types::BigInt;
        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        diesel::sql_query(doomed_closure_delete_sql("id = $1"))
            .bind::<BigInt, _>(layer_id)
            .execute(&mut *connection)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to delete eph layer: {}", e))?;

        Ok(())
    }

    /// Touch the last_used timestamps of ephemeral layers in one round trip
    /// (throttled: rows fresher than an hour are skipped by the WHERE
    /// clause, so repeated hits cost a no-op statement, not a write).
    pub async fn touch_eph_layers(&self, layer_ids: &[i64]) -> Result<()> {
        if layer_ids.is_empty() {
            return Ok(());
        }
        use crate::schema_diesel::layers;
        use diesel::sql_types::Bool;
        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let query = diesel::update(layers::table.filter(layers::id.eq_any(layer_ids)).filter(
            diesel::dsl::sql::<Bool>("last_used < now() - interval '1 hour'"),
        ))
        .set(layers::last_used.eq(diesel::dsl::now));
        super::sql_trace::record(SqlPath::DirectLoad, &query)
            .time(query.execute(&mut *connection))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to touch eph layers: {}", e))?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Per-root root-shard identity: identical verb inputs against different
    /// roots key different root shards, the fold is stable per (root, hash),
    /// and — the reuse property — the domain tag is disjoint from the older
    /// multi-root fold so upgrades strand (rather than alias) old cache rows.
    #[test]
    fn root_shard_hash_scopes_cache_per_root() {
        let verb_hash = [7u8; 32];
        let r1 = RootLayer {
            project_id: 1,
            id: 1,
            name: "p1".to_string(),
            hash: vec![0x11; 32],
        };
        let r2 = RootLayer {
            project_id: 2,
            id: 2,
            name: "p2".to_string(),
            hash: vec![0x22; 32],
        };

        let k1 = root_shard_hash(&r1, &verb_hash);
        let k2 = root_shard_hash(&r2, &verb_hash);
        assert_ne!(k1, k2, "different roots must key different root shards");
        assert_ne!(k1, verb_hash, "salting must change the verb hash");
        assert_eq!(
            k1,
            root_shard_hash(&r1, &verb_hash),
            "same (root, verb hash) must fold deterministically"
        );
    }

    /// Layer-shard keys: distinct per (layer, root shard), deterministic, and
    /// disjoint from the selection-shard key family and the raw root-shard
    /// hash — the property the `layer-shard-v1` domain tag exists to
    /// guarantee.
    #[test]
    fn layer_shard_hash_is_layer_scoped_and_disjoint() {
        let root_shard = [9u8; 32];
        let k1 = layer_shard_hash(-1001, &root_shard);
        let k2 = layer_shard_hash(-1002, &root_shard);
        assert_ne!(k1, k2, "different layers must key different layer shards");
        assert_eq!(
            k1,
            layer_shard_hash(-1001, &root_shard),
            "same (layer, root shard) must fold deterministically"
        );
        // A different root shard (different verb inputs) ⇒ a different
        // layer-shard key.
        assert_ne!(
            k1,
            layer_shard_hash(-1001, &[1u8; 32]),
            "a different root-shard hash must key a different layer shard"
        );
        // Disjoint from the selection-shard key over the SAME ids — the domain
        // tags (`layer-shard-v1` vs `selection-shard-v1`) keep them apart.
        assert_ne!(
            k1,
            selection_shard_hash(-1001, &root_shard, &[]),
            "layer-shard and selection-shard keys must never collide"
        );
        assert_ne!(
            k1, root_shard,
            "a layer-shard key must differ from the root-shard hash it folds"
        );
    }

    // ===================================================================
    // N-way layer sharding.
    //
    // Nothing in production writes ephemeral CONTENT (objects/content_store
    // on a negative layer), so N-way is byte-identical to 2-way until such a
    // feature exists.  These tests hand-seed synthetic eph content — the only
    // way to make `V(L_k)` non-empty — to prove: (a) the shard-set
    // enumeration, (b) the content scan is a union-homomorphism over layers
    // `V([L1,L2]) = V(L1) ∪ V(L2)`, and (c) the headline caching property —
    // extending the chain re-materialises ONLY the new layer's shard while
    // every prior layer shard (and the root shard) is a cache hit.
    // ===================================================================

    /// Seed a positive root layer plus two ephemeral CONTENT layers (-1001,
    /// -1002) chained under it, each carrying one object whose content holds
    /// the literal "NWAYNEEDLE".  The sign check `(id>0)=(layer>0)` is honoured:
    /// negative object ids live on negative layers.
    async fn seed_nway_content(index: &Index) -> Result<()> {
        use diesel_async::RunQueryDsl;
        let conn = &mut index
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;
        diesel::sql_query(
            "INSERT INTO index.layers (id, parent_id, hash, kind, populated) \
             OVERRIDING SYSTEM VALUE VALUES \
             (1000001, NULL, decode(md5('nway-root'),'hex'), 'root', TRUE), \
             (-1001, 1000001, decode(md5('nway-eph-1'),'hex'), 'layer', TRUE), \
             (-1002, -1001, decode(md5('nway-eph-2'),'hex'), 'layer', TRUE)",
        )
        .execute(&mut *conn)
        .await?;
        diesel::sql_query(
            "INSERT INTO index.projects (id, project_name, root_path, root_layer_id) \
             VALUES (1, 'nway_proj', '/p1', 1000001)",
        )
        .execute(&mut *conn)
        .await?;
        diesel::sql_query(
            "INSERT INTO index.content_store (content_hash, content) VALUES \
             ('nway_cs_1', E'NWAYNEEDLE alpha'), \
             ('nway_cs_2', E'NWAYNEEDLE beta')",
        )
        .execute(&mut *conn)
        .await?;
        diesel::sql_query(
            "INSERT INTO index.objects \
             (id, project_id, module_path, filesystem_path, filetype, content_hash, layer) \
             VALUES \
             (-2001, 1, 'nway1.c', '/p1/nway1.c', 'cc', 'nway_cs_1', -1001), \
             (-2002, 1, 'nway2.c', '/p1/nway2.c', 'cc', 'nway_cs_2', -1002)",
        )
        .execute(&mut *conn)
        .await?;
        Ok(())
    }

    fn nway_root() -> RootLayer {
        RootLayer {
            project_id: 1,
            id: 1000001,
            name: "p1".to_string(),
            hash: vec![0x11; 32],
        }
    }

    // No-op populates: the cache-reuse property is a function of the layer
    // shard's KEY and layer row, not its contents, so these tests need no real
    // scan.
    fn nway_noop_root_shard<'b>(
        _txn: &'b mut EphTransaction<'_>,
        _root: &'b RootLayer,
    ) -> EphScopedFut<'b, bool> {
        Box::pin(async { Ok(false) })
    }
    fn nway_noop_selection_shard<'b>(
        _txn: &'b mut EphTransaction<'_>,
        _root: &'b RootLayer,
        _root_shard_ref: RootShardRef,
    ) -> EphScopedFut<'b, bool> {
        Box::pin(async { Ok(false) })
    }
    fn nway_noop_layer_shard<'b>(
        _txn: &'b mut EphTransaction<'_>,
        _root: &'b RootLayer,
        _layer_id: i64,
        _root_shard_ref: RootShardRef,
    ) -> EphScopedFut<'b, bool> {
        Box::pin(async { Ok(false) })
    }

    #[tokio::test(flavor = "current_thread")]
    async fn nway_shard_scan_unions_per_layer_and_enumerates_content() -> Result<()> {
        let docker = testcontainers::clients::Cli::default();
        let (_node, url) = crate::symbols_test::start_postgres(&docker);
        crate::symbols_test::wait_for_postgres(&url).await?;
        let index = Index::connect(&url).await?;
        seed_nway_content(&index).await?;

        // (a) Shard set: content-bearing eph layers, grouped by project,
        //     filtered to layer<0.  Root-only visibility yields none (roots
        //     are positive), which is exactly why production stays 2-way.
        let grouped = index
            .eph_content_layers_grouped(&[1000001, -1001, -1002])
            .await?;
        let mut got = grouped.get(&1).cloned().unwrap_or_default();
        got.sort();
        assert_eq!(
            got,
            vec![-1002, -1001],
            "both eph content layers of project 1 must be enumerated"
        );
        assert!(
            index
                .eph_content_layers_grouped(&[1000001])
                .await?
                .is_empty(),
            "root-only visibility ⇒ empty shard set (no eph content) ⇒ prod byte-identical"
        );

        // (b) The content scan is a union-homomorphism over layers: each
        //     single-layer shard is a disjoint singleton, and the two-layer
        //     shard is exactly their union.
        let conn = &mut index.pool.get().await.map_err(|e| anyhow::anyhow!("{e}"))?;
        let filter = NodePredicate::and(vec![]);
        let (m1, _) = Index::search_content_matches_on(
            &mut *conn,
            "NWAYNEEDLE",
            false,
            false,
            &filter,
            500,
            1,
            &[-1001],
            true,
            None,
        )
        .await?;
        assert_eq!(
            m1.iter().map(|m| m.object_id).collect::<Vec<_>>(),
            vec![-2001],
            "V(L=-1001) = the object on that layer"
        );
        let (m2, _) = Index::search_content_matches_on(
            &mut *conn,
            "NWAYNEEDLE",
            false,
            false,
            &filter,
            500,
            1,
            &[-1002],
            true,
            None,
        )
        .await?;
        assert_eq!(
            m2.iter().map(|m| m.object_id).collect::<Vec<_>>(),
            vec![-2002],
            "V(L=-1002) = the object on that layer"
        );
        let (m12, _) = Index::search_content_matches_on(
            &mut *conn,
            "NWAYNEEDLE",
            false,
            false,
            &filter,
            500,
            1,
            &[-1001, -1002],
            true,
            None,
        )
        .await?;
        let mut ids: Vec<i32> = m12.iter().map(|m| m.object_id).collect();
        ids.sort();
        assert_eq!(
            ids,
            vec![-2002, -2001],
            "V([L1,L2]) must equal V(L1) ∪ V(L2)"
        );

        // Scope-fusion: constrain matches to object -2001's whole byte-range —
        // only its match survives, -2002's is dropped.
        let (m_scoped, _) = Index::search_content_matches_on(
            &mut *conn,
            "NWAYNEEDLE",
            false,
            false,
            &filter,
            500,
            1,
            &[-1001, -1002],
            true,
            Some(&[(-2001, 0, i32::MAX)]),
        )
        .await?;
        assert_eq!(
            m_scoped.iter().map(|m| m.object_id).collect::<Vec<_>>(),
            vec![-2001],
            "scope=(-2001, whole range) keeps only -2001's match"
        );

        // An empty scope means the container resolved to nothing => no matches.
        let (m_empty_scope, _) = Index::search_content_matches_on(
            &mut *conn,
            "NWAYNEEDLE",
            false,
            false,
            &filter,
            500,
            1,
            &[-1001, -1002],
            true,
            Some(&[]),
        )
        .await?;
        assert!(
            m_empty_scope.is_empty(),
            "an empty scope (container matched nothing) drops all matches"
        );
        Ok(())
    }

    #[tokio::test(flavor = "current_thread")]
    async fn nway_layer_shards_reuse_across_chain_extension() -> Result<()> {
        let docker = testcontainers::clients::Cli::default();
        let (_node, url) = crate::symbols_test::start_postgres(&docker);
        crate::symbols_test::wait_for_postgres(&url).await?;
        let index = Index::connect(&url).await?;
        seed_nway_content(&index).await?;

        let input_hash = [42u8; 32];

        // Run A: chain = [L=-1001].
        let mut eph_a = EphContext::rooted(vec![nway_root()]);
        eph_a.push_materialisation(&[(1000001, -1001)]);
        let a = index
            .with_partitioned_layers(
                &eph_a,
                &input_hash,
                &[],
                nway_noop_root_shard,
                nway_noop_selection_shard,
                Some(nway_noop_layer_shard),
            )
            .await?;

        let root_shard_a = a
            .iter()
            .find(|l| l.role == ShardRole::Root)
            .expect("a root shard");
        assert!(
            root_shard_a.outcome.created,
            "the root shard is cold on first run"
        );
        let layer_shards_a: Vec<_> = a.iter().filter(|l| l.role == ShardRole::Layer).collect();
        assert_eq!(
            layer_shards_a.len(),
            1,
            "one visible content layer ⇒ one layer shard, got {:?}",
            a
        );
        assert!(
            layer_shards_a[0].outcome.created,
            "the layer shard is cold on first run"
        );
        assert_eq!(
            index
                .eph_layer_meta(layer_shards_a[0].outcome.layer_id)
                .await?
                .parent_id,
            Some(-1001),
            "the layer shard parents on the layer it shards"
        );
        let layer_shard_a_id = layer_shards_a[0].outcome.layer_id;
        let root_shard_a_id = root_shard_a.outcome.layer_id;

        // Ordering even for a single-layer-shard run: root shard → layer shard
        // → selection shard, so the selection shard is the deterministic tip.
        assert_eq!(
            a.get(0).map(|l| l.role),
            Some(ShardRole::Root),
            "the root shard must be first, got {:?}",
            a
        );
        assert_eq!(
            a.last().map(|l| l.role),
            Some(ShardRole::Selection),
            "the selection shard must be last (tip) on run A, got {:?}",
            a
        );

        // Run B: chain = [L=-1001, L=-1002] — a new tip appended.
        let mut eph_b = EphContext::rooted(vec![nway_root()]);
        eph_b.push_materialisation(&[(1000001, -1001)]);
        eph_b.push_materialisation(&[(1000001, -1002)]);
        let b = index
            .with_partitioned_layers(
                &eph_b,
                &input_hash,
                &[],
                nway_noop_root_shard,
                nway_noop_selection_shard,
                Some(nway_noop_layer_shard),
            )
            .await?;

        // The root shard is chain-independent, so it is reused unchanged.
        let root_shard_b = b
            .iter()
            .find(|l| l.role == ShardRole::Root)
            .expect("a root shard");
        assert!(
            !root_shard_b.outcome.created,
            "the root shard must be reused across the chain extension"
        );
        assert_eq!(
            root_shard_b.outcome.layer_id, root_shard_a_id,
            "same root-shard row"
        );

        // The headline: the -1001 layer shard reappears by the SAME layer_id as
        // a cache hit; only the newly-appended -1002 layer's shard is cold.
        // Under 2-way the whole selection shard went cold here.
        let layer_shards_b: Vec<_> = b.iter().filter(|l| l.role == ShardRole::Layer).collect();
        assert_eq!(
            layer_shards_b.len(),
            2,
            "two visible content layers ⇒ two layer shards, got {:?}",
            b
        );
        let reused = layer_shards_b
            .iter()
            .find(|l| l.outcome.layer_id == layer_shard_a_id)
            .expect("the L=-1001 layer shard must reappear by the same layer_id");
        assert!(
            !reused.outcome.created,
            "the non-tip layer shard must be a cache HIT — the core N-way property"
        );
        assert_eq!(
            index
                .eph_layer_meta(reused.outcome.layer_id)
                .await?
                .parent_id,
            Some(-1001),
        );
        let fresh: Vec<_> = layer_shards_b
            .iter()
            .filter(|l| l.outcome.layer_id != layer_shard_a_id)
            .collect();
        assert_eq!(fresh.len(), 1, "exactly one new layer shard");
        assert!(
            fresh[0].outcome.created,
            "only the new tip layer's shard is materialised cold"
        );
        assert_eq!(
            index
                .eph_layer_meta(fresh[0].outcome.layer_id)
                .await?
                .parent_id,
            Some(-1002),
            "the fresh layer shard covers the newly-appended tip L=-1002"
        );

        // Ordering / tip: the (empty) selection shard is emitted LAST, so it
        // — not a nondeterministically-ordered layer shard — is the root's
        // tip, keeping downstream selection-shard keys stable.
        assert_eq!(
            b.last().map(|l| l.role),
            Some(ShardRole::Selection),
            "the selection shard must be the last (tip) layer, got {:?}",
            b
        );
        assert!(
            b.iter().rposition(|l| l.role == ShardRole::Layer).unwrap()
                < b.iter()
                    .rposition(|l| l.role == ShardRole::Selection)
                    .unwrap(),
            "every layer shard must precede the selection shard, got {:?}",
            b
        );
        Ok(())
    }

    // A layer-shard populate that materialises the shard's real content: it
    // finds the object seeded on `L_j` and inserts one instance for it,
    // mirroring what `sharded_scan`'s scan does.  Used to prove that with the
    // selection shard a no-op, reading across root + layer + selection shards
    // returns each match exactly ONCE (no double-count).
    fn nway_content_layer_shard<'b>(
        txn: &'b mut EphTransaction<'_>,
        root: &'b RootLayer,
        layer_id: i64,
        _root_shard_ref: RootShardRef,
    ) -> EphScopedFut<'b, bool> {
        Box::pin(async move {
            let filter = NodePredicate::and(vec![]);
            let (matches, _) = Index::search_content_matches_on(
                txn.connection(),
                "NWAYNEEDLE",
                false,
                false,
                &filter,
                500,
                root.project_id,
                &[layer_id],
                true,
                None,
            )
            .await?;
            if matches.is_empty() {
                return Ok(false);
            }
            // `path` is an ltree, so it must be a valid label (no `:`/`-`).
            let label = format!("nway_{}", layer_id.unsigned_abs());
            let mut sym_batch = LayerBatch::new();
            sym_batch.symbols.push(EphSymbolRow {
                name: format!("nway:{layer_id}"),
                path: label.clone(),
                project_id: root.project_id,
                symbol_type: crate::db_diesel::SYMBOL_TYPE_CONTENT,
                scope: None,
                leaf_name: label,
            });
            let symbol_ids = txn.insert_batch(&sym_batch, root.project_id).await?;
            let mut inst_batch = LayerBatch::new();
            for m in &matches {
                inst_batch.instances.push(EphInstanceRow {
                    symbol_id: symbol_ids[0],
                    object_id: m.object_id,
                    start: m.start_byte as i64,
                    end: m.end_byte as i64,
                    instance_type: crate::db_diesel::INSTANCE_TYPE_DEFINITION,
                });
            }
            txn.insert_batch(&inst_batch, root.project_id).await?;
            Ok(false)
        })
    }

    #[tokio::test(flavor = "current_thread")]
    async fn nway_selection_shard_is_noop_so_no_double_count() -> Result<()> {
        let docker = testcontainers::clients::Cli::default();
        let (_node, url) = crate::symbols_test::start_postgres(&docker);
        crate::symbols_test::wait_for_postgres(&url).await?;
        let index = Index::connect(&url).await?;
        seed_nway_content(&index).await?;

        // Chain over both content layers; the layer shards carry the content,
        // the selection shard is the no-op marker.
        let mut eph = EphContext::rooted(vec![nway_root()]);
        eph.push_materialisation(&[(1000001, -1001)]);
        eph.push_materialisation(&[(1000001, -1002)]);
        let layers = index
            .with_partitioned_layers(
                &eph,
                &[7u8; 32],
                &[],
                nway_noop_root_shard,
                nway_noop_selection_shard,
                Some(nway_content_layer_shard),
            )
            .await?;

        // The selection shard holds ZERO rows (no-op) while each layer shard
        // holds its layer's single match.
        let selection_shard = layers
            .iter()
            .find(|l| l.role == ShardRole::Selection)
            .expect("a selection-shard marker");
        assert_eq!(
            index
                .count_eph_rows_for_layer(selection_shard.outcome.layer_id)
                .await?,
            (0, 0),
            "the selection shard must stay empty — content lives in the layer shards"
        );
        let layer_shards: Vec<_> = layers
            .iter()
            .filter(|l| l.role == ShardRole::Layer)
            .collect();
        assert_eq!(layer_shards.len(), 2, "one layer shard per content layer");
        for layer_shard in &layer_shards {
            let (_syms, insts) = index
                .count_eph_rows_for_layer(layer_shard.outcome.layer_id)
                .await?;
            assert_eq!(insts, 1, "each layer shard holds its layer's single match");
        }

        // The union read across ALL of this statement's layers returns each
        // match exactly once — no selection/layer shard double-count.
        let all_ids: Vec<i64> = layers.iter().map(|l| l.outcome.layer_id).collect();
        let instance_ids = index.get_eph_instance_ids_for_layers(&all_ids).await?;
        assert_eq!(
            instance_ids.len(),
            2,
            "exactly two instances (one per content layer), no duplicates; got {:?}",
            instance_ids
        );
        Ok(())
    }

    #[tokio::test(flavor = "current_thread")]
    async fn nway_loc_shard_scan_resolves_eph_content_per_layer() -> Result<()> {
        let docker = testcontainers::clients::Cli::default();
        let (_node, url) = crate::symbols_test::start_postgres(&docker);
        crate::symbols_test::wait_for_postgres(&url).await?;
        let index = Index::connect(&url).await?;
        seed_nway_content(&index).await?;

        let conn = &mut index.pool.get().await.map_err(|e| anyhow::anyhow!("{e}"))?;
        // loc's path lookup (`find_objects_by_path_on`) shards the same way as
        // search: bound to `[L_j]` with `eph_branch`, each eph content layer
        // resolves only its OWN object, and a layer never resolves a path that
        // lives on a different layer.
        let m1 =
            Index::find_objects_by_path_on(&mut *conn, "/p1/nway1.c", None, &[-1001], true).await?;
        let ids1: Vec<i32> = m1.iter().map(|(fid, _)| (*fid).into()).collect();
        assert_eq!(ids1, vec![-2001], "loc on L=-1001 resolves its object");

        let m2 =
            Index::find_objects_by_path_on(&mut *conn, "/p1/nway2.c", None, &[-1002], true).await?;
        let ids2: Vec<i32> = m2.iter().map(|(fid, _)| (*fid).into()).collect();
        assert_eq!(ids2, vec![-2002], "loc on L=-1002 resolves its object");

        // Cross-shard isolation: nway1.c lives on -1001, not on -1002.
        let none =
            Index::find_objects_by_path_on(&mut *conn, "/p1/nway1.c", None, &[-1002], true).await?;
        assert!(
            none.is_empty(),
            "a path must not resolve on a layer it doesn't live on, got {:?}",
            none
        );
        Ok(())
    }
}
