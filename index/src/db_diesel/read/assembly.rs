//! Edges among a settled answer: reference edges and containment edges
//! between instances that are both in it.

use super::*;

impl Index {
    /// Discover all reference edges between a set of selected instances.
    /// Returns the ref edges among `instance_ids` and, second, the source
    /// instance ids whose out-edge list was truncated by the E1 per-node cap
    /// (empty unless `eph.edge_cap() > 0`).  Truncation is assembly capping:
    /// the node set is already settled, so a truncated node is paginable, never
    /// a reason to flag a selection or warn.
    pub async fn find_edges_between(
        &self,
        instance_ids: &[i64],
        eph: &EphContext,
    ) -> Result<(Vec<ImplicitEdge>, Vec<i64>)> {
        let visible_ids = eph.visible_ids();
        let eph_ids: &[i64] = &visible_ids;
        if instance_ids.is_empty() {
            return Ok((vec![], vec![]));
        }
        // E1 assembly cap: `Some(cap + 1)` bounds the fetch per source node;
        // `None` leaves the query untouched (the default, cap disabled).
        let edge_cap = eph.edge_cap();
        let edge_limit: Option<ReadLimit> =
            (edge_cap > 0).then(|| ReadLimit::one_more_than(edge_cap));
        // Canonicalize the candidate ids: eq_any membership is
        // order-insensitive, but the rendered binds are part of the cache
        // key — a caller iterating a HashSet would otherwise re-key this
        // (expensive) query on every request.
        let mut instance_ids = instance_ids.to_vec();
        instance_ids.sort_unstable();
        instance_ids.dedup();
        let instance_ids = &instance_ids[..];

        let _span = tracing::info_span!(
            "find_edges_between",
            count = instance_ids.len(),
            eph_count = eph_ids.len(),
        )
        .entered();
        let t0 = std::time::Instant::now();

        // CTE-materialised candidate set: PG's planner picks a much
        // better nested-loop join order when it knows the from/to
        // candidate set is exactly 52-ish rows.  Without the CTE, the
        // planner with empty `$2` (no ephemeral layers visible) picks
        // a to_inst → sr (by to_symbol, ~2.7K rows per to_inst) →
        // from_inst (GIST) plan and scans ~141K rows; with the CTE
        // materialised, it scans ~2.7K and runs ~1000× faster on the
        // empty-eph case while staying ~equivalent on the non-empty
        // case.  See the EXPLAIN-ANALYZE comparison documented in
        // the commit that added this.
        //
        // The CTE body is built via typed Diesel DSL so it tracks
        // `symbol_instances` schema changes automatically.  The outer
        // SELECT's projection is bespoke (DISTINCT ON + custom column
        // aliases) and stays as raw SQL inside `EdgesBetween`;
        // its single bind (eph_ids for `sr.layer`) goes through
        // `push_bind_param` so the final query has only typed binds.
        // No composite filter reaches this query, so it always partitions.
        // The eph branch's guard is rendered inside `EdgesBetween`'s
        // walk_ast (raw outer SQL) from the token snapshot.
        let mut results: Vec<ImplicitEdge> = self
            .cached_load_partitioned(eph, false, None, |vis| {
                With::new(
                    find_edges_relations(instance_ids.to_vec(), vis),
                    EdgesBetween {
                        vis: vis.snapshot(),
                        edge_limit: edge_limit.map(ReadLimit::get),
                    },
                )
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to find edges between instances: {}", e))?;

        // Restore the legacy single-query `DISTINCT ON (from_inst.id, sr.id)
        // ... ORDER BY from_inst.id, sr.id, to_inst.id` invariant ACROSS the
        // merged branches: each branch ran its own DISTINCT ON, so a
        // (from, ref) pair whose target symbol has both a persistent and an
        // eph instance yields one row per branch.  Downstream dedups edges
        // by (from_instance, to_symbol, occurrence) with first-row-wins, so
        // without this collapse the winner would be picked by merge order
        // (persistent first) instead of min to_instance_id — silently
        // retargeting implicit edges away from eph instances (negative ids
        // sort first, so legacy picked the eph one).
        results.sort_unstable_by_key(|e| (e.from_instance_id, e.ref_id, e.to_instance_id));
        results.dedup_by_key(|e| (e.from_instance_id, e.ref_id));

        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            result_rows = results.len(),
            result_bytes = super::sql_cache::vec_weight(&results),
            "find_edges_between completed",
        );

        for edge in &results {
            if is_eph_leak(edge.sr_layer, eph_ids)
                || is_eph_leak(edge.from_layer, eph_ids)
                || is_eph_leak(edge.to_layer, eph_ids)
            {
                tracing::error!(?eph_ids, "layer leak in find_edges_between");
                anyhow::bail!("internal error: ephemeral layer isolation violation");
            }
        }

        // E1: enforce the per-node cap on the merged, deduped edge set (the SQL
        // `edge_cap + 1` above only bounds the fetch per branch) and record
        // which source nodes were truncated.  `results` is sorted by
        // (from_instance_id, ref_id, to_instance_id), so each node's edges are
        // a contiguous run; keep the first `edge_cap` by ref_id, drop the rest,
        // and note the node as paginable.  No selection flag, no warning.
        let mut truncated: Vec<i64> = Vec::new();
        if let Some(edge_limit) = edge_limit {
            let mut kept: Vec<ImplicitEdge> = Vec::with_capacity(results.len());
            let mut i = 0;
            while i < results.len() {
                let from = results[i].from_instance_id;
                let mut j = i;
                while j < results.len() && results[j].from_instance_id == from {
                    j += 1;
                }
                if edge_limit.is_cut(j - i) {
                    truncated.push(from);
                    kept.extend_from_slice(&results[i..i + edge_cap]);
                } else {
                    kept.extend_from_slice(&results[i..j]);
                }
                i = j;
            }
            results = kept;
        }

        Ok((results, truncated))
    }

    /// Containment edges among a bounded set of instances — the has-side
    /// counterpart of [`Index::find_edges_between`].
    ///
    /// `collect_has_edges` only ever emits a containment whose BOTH endpoints
    /// are in the answer, but it used to find them by reading every
    /// statement's `has_parents`/`has_children` family, which made the cost of
    /// the ANSWER proportional to the cost of the NEIGHBOURHOOD: bare
    /// `mod("amdgpu")` fetched 178,807 rows / 118 MB to emit **zero**
    /// has-edges.  Asking the question directly bounds the work by the answer,
    /// exactly as `find_edges_between` already does for reference edges.
    ///
    /// The JOIN mirrors `build_has_children_inner` — the same `level` rule,
    /// the same layer visibility, the same self-exclusion — because both go
    /// through the same builders rather than a hand-written equivalent.
    ///
    /// What it deliberately does NOT carry is the owning statement's
    /// `compose_has_children`/scope-ids.  Those narrowed a statement's
    /// neighbourhood FAMILY; a containment between two nodes that are both in
    /// the answer is a fact about the data, not about which statement happened
    /// to select them.  This is a behaviour change: a pair the old traversal
    /// missed — because neither endpoint's statement family recorded it — now
    /// gets its edge.
    pub async fn find_has_edges_between(
        &self,
        instance_ids: &[i64],
        eph: &EphContext,
    ) -> Result<Vec<ContainmentEdge>> {
        let visible_ids = eph.visible_ids();
        let eph_ids: &[i64] = &visible_ids;
        if instance_ids.is_empty() {
            return Ok(vec![]);
        }
        // Canonicalize: membership is order-insensitive but the rendered binds
        // are part of the SQL-cache key (same reason as `find_edges_between`).
        // Callers already pass `canonical_ids` output; re-doing it here keeps
        // the cache key correct for any caller that does not.
        let mut instance_ids = instance_ids.to_vec();
        if !instance_ids.is_sorted() {
            instance_ids.sort_unstable();
        }
        instance_ids.dedup();

        let _span = tracing::info_span!(
            "find_has_edges_between",
            count = instance_ids.len(),
            eph_count = eph_ids.len(),
        )
        .entered();
        let t0 = std::time::Instant::now();

        let ids = instance_ids;
        let rows: Vec<(Symbol, SymbolInstance, Symbol, SymbolInstance, Object)> = self
            .cached_load_partitioned(eph, false, None, |vis| {
                use crate::schema_diesel::symbol_instances;
                let contained_instance = super::mixins::CONTAINED_INSTANCE_ALIAS;
                let candidates = has_children_candidates(ids.clone(), vis);
                // Both ENDS bound: the container side by the candidates, the
                // contained side here.  That is the whole point — an
                // unbounded contained side is the 178,807-row fetch.
                let between =
                    build_has_children_query(&InstanceSet::Of(candidates.name().clone()), vis)
                        .filter(
                            contained_instance
                                .field(symbol_instances::dsl::id)
                                .eq_any(ids.clone()),
                        )
                        .filter(vis.guard());
                With::new(vec![candidates], between)
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to find containment between instances: {}", e))?;

        let results: Vec<ContainmentEdge> = rows
            .into_iter()
            .map(
                |(parent_symbol, parent_instance, child_symbol, child_instance, _object)| {
                    ContainmentEdge {
                        parent_symbol: parent_symbol.id,
                        parent_instance: parent_instance.id,
                        parent_offset_range: parent_instance.offset_range,
                        child_symbol: child_symbol.id,
                        child_instance: child_instance.id,
                        parent_symbol_layer: parent_symbol.layer,
                        parent_instance_layer: parent_instance.layer,
                        child_symbol_layer: child_symbol.layer,
                        child_instance_layer: child_instance.layer,
                    }
                },
            )
            .collect();

        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            result_rows = results.len(),
            "find_has_edges_between completed",
        );

        for edge in &results {
            if is_eph_leak(edge.parent_symbol_layer, eph_ids)
                || is_eph_leak(edge.parent_instance_layer, eph_ids)
                || is_eph_leak(edge.child_symbol_layer, eph_ids)
                || is_eph_leak(edge.child_instance_layer, eph_ids)
            {
                tracing::error!(?eph_ids, "layer leak in find_has_edges_between");
                anyhow::bail!("internal error: ephemeral layer isolation violation");
            }
        }

        Ok(results)
    }
}

/// One containment pair returned by [`Index::find_has_edges_between`].
///
/// Carries the parent's offset range because the consumer keeps the TIGHTEST
/// container per child, and all four joined layers because every row leaving
/// the index is leak-checked on every layer it was joined through — the same
/// breadth as `select_has_parents`/`find_child_instance_ids`.
#[derive(Debug, Clone)]
pub struct ContainmentEdge {
    pub parent_symbol: i64,
    pub parent_instance: i64,
    pub parent_offset_range: (std::ops::Bound<i32>, std::ops::Bound<i32>),
    pub child_symbol: i64,
    pub child_instance: i64,
    pub parent_symbol_layer: i64,
    pub parent_instance_layer: i64,
    pub child_symbol_layer: i64,
    pub child_instance_layer: i64,
}

/// Edge discovered between two selected instances via DB query.
///
/// Derives both `QueryableByName` (for legacy raw `sql_query` callers)
/// and `Queryable` (for the typed `EdgesBetween` query that
/// loads positionally from a tuple `SqlType`).
#[derive(diesel::QueryableByName, diesel::Queryable, Debug, Clone)]
pub struct ImplicitEdge {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    pub ref_id: i64,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    pub to_symbol: i64,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    pub from_object: i32,
    #[diesel(sql_type = diesel::sql_types::Int4range)]
    pub from_offset_range: (std::ops::Bound<i32>, std::ops::Bound<i32>),
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    pub to_instance_id: i64,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    pub from_instance_id: i64,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    pub sr_layer: i64,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    pub from_layer: i64,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    pub to_layer: i64,
    /// What the reference says about its target (`symbol_refs.roles`,
    /// `symbol_refs.relation`); read through [`crate::roles::Stated`].
    #[diesel(sql_type = diesel::sql_types::SmallInt)]
    pub roles: i16,
    #[diesel(sql_type = diesel::sql_types::SmallInt)]
    pub relation: i16,
}
