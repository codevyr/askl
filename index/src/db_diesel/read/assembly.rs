//! What a settled answer reads for itself: reference edges and containment
//! edges between instances that are both in it, and the comments of its
//! symbols.

use super::*;

/// The comments of an answer's symbols ([`Index::comments_of`]): their
/// rows, and whether the read was cut.
#[derive(Debug, Default)]
pub struct Comments {
    pub nodes: Vec<SelectionNode>,
    /// The read stopped at its limit: some symbol may have a comment that
    /// is not among `nodes`.
    pub cut: bool,
}

impl Index {
    /// THE COMMENTS OF THE ANSWER'S SYMBOLS (unit BC; `DECISIONS.md` §4j,
    /// working choice 2): every `documentation` instance of `symbols` in the
    /// layers the request sees, wherever it is (a comment in a header is
    /// the comment of a function defined in a `.c` file all the same).
    ///
    /// One read for all of the answer's symbols, bounded like every other
    /// read: at most the read cap's rows (`ReadLimit::of`), in no order.  A
    /// merged name has thousands of instances and few comments, so the
    /// bound is rarely met; when it is, `cut` says some comments may be
    /// missing.  The rows name no statement.
    pub async fn comments_of(&self, symbols: &[SymbolId], eph: &EphContext) -> Result<Comments> {
        use crate::schema_diesel::symbol_instances;

        if symbols.is_empty() {
            return Ok(Comments::default());
        }
        // Canonical order: the ids are rendered binds, part of the
        // SQL-cache key.
        let mut ids: Vec<i64> = symbols.iter().map(|s| s.0).collect();
        ids.sort_unstable();
        ids.dedup();
        let limit = ReadLimit::of(eph);
        let rows: Vec<(Symbol, SymbolInstance, Object, Project)> = self
            .cached_load_partitioned(eph, Some(limit), |vis| {
                build_current_query(vis)
                    .filter(symbol_instances::symbol.eq_any(ids.clone()))
                    .filter(symbol_instances::instance_type.eq(mixins::INSTANCE_TYPE_DOCUMENTATION))
                    .limit(limit.get())
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to read the comments of the answer: {}", e))?;
        let cut = limit.is_cut(rows.len());
        let nodes = rows
            .into_iter()
            .map(|(symbol, symbol_instance, object, project)| SelectionNode {
                symbol,
                symbol_instance,
                object,
                project,
                query_statements: vec![],
            })
            .collect();
        Ok(Comments { nodes, cut })
    }

    /// Discover all reference edges between a set of selected instances.
    /// Returns the ref edges among `instance_ids` and, second, the source
    /// instance ids whose out-edge list was truncated by the E1 per-node cap
    /// (empty unless `eph.edge_cap() > 0`).  Truncation is assembly capping:
    /// the node set is already settled, so a truncated node is paginable, never
    /// a reason to flag a selection or warn.
    pub async fn find_edges_between(
        &self,
        instance_ids: &[SymbolInstanceId],
        eph: &EphContext,
    ) -> Result<(Vec<ImplicitEdge>, Vec<SymbolInstanceId>)> {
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
        let instance_ids = canonical_ids(instance_ids.iter().copied());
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
        // `symbol_instances` schema changes automatically.  The steps after
        // it read the smaller side (`find_edges_relations`, unit UE2: the
        // candidates' extents, or the target symbols, decided in the
        // statement by two bounded counts; the rows are the same either
        // way).  Their layer binds (the three members: the reference, the
        // instance it sits in, the one it ends on) and the outer query's
        // cap are bound parameters, so the final query has only typed binds.
        // No composite filter reaches this query, so it always partitions.
        let mut results: Vec<ImplicitEdge> = self
            .cached_load_partitioned(eph, None, |vis| {
                With::new(
                    find_edges_relations(instance_ids.to_vec(), vis),
                    EdgesBetween::new(edge_limit.map(ReadLimit::get)),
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
        let mut truncated: Vec<SymbolInstanceId> = Vec::new();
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
                    truncated.push(SymbolInstanceId::of_column(from));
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

    /// The containment edges of an answer (unit U5): for the shown rows
    /// `instance_ids` (the instances of the symbols the answer shows), every
    /// visible instance of a shown symbol that one of them holds in its
    /// interval, as (shown row, held instance) pairs.  The held instance is
    /// any instance of the symbol, one of `instance_ids` or not: a `has`
    /// line pairs a parent thing with a child SYMBOL, so a header's node
    /// holds a shown function through its declaration although the
    /// function's statement kept only the definition.  The held instance is
    /// the edge's witness.
    ///
    /// Bounded by the answer, as `find_edges_between` is: the rows are the
    /// shown rows' and the symbols the shown symbols; which of the two sides
    /// is read is decided in the statement ([`has_edges_relations`]).
    ///
    /// It carries none of a statement's `compose_has_children` or scope: a
    /// containment between a shown row and a shown symbol is a fact about
    /// the data, not about which statement selected them.
    pub async fn find_has_edges_between(
        &self,
        instance_ids: &[SymbolInstanceId],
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
        let instance_ids = canonical_ids(instance_ids.iter().copied());

        let _span = tracing::info_span!(
            "find_has_edges_between",
            count = instance_ids.len(),
            eph_count = eph_ids.len(),
        )
        .entered();
        let t0 = std::time::Instant::now();

        // No composite filter reaches this read, so it always partitions:
        // the members are the held instance and the shown row.
        let results: Vec<ContainmentEdge> = self
            .cached_load_partitioned(eph, None, |vis| {
                With::new(
                    has_edges_relations(instance_ids.clone(), vis, HeldSide::DECIDED),
                    HasEdgesBetween,
                )
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to find containment between instances: {}", e))?;

        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            result_rows = results.len(),
            "find_has_edges_between completed",
        );

        for edge in &results {
            if is_eph_leak(edge.parent_layer, eph_ids) || is_eph_leak(edge.child_layer, eph_ids) {
                tracing::error!(?eph_ids, "layer leak in find_has_edges_between");
                anyhow::bail!("internal error: ephemeral layer isolation violation");
            }
        }

        Ok(results)
    }
}

/// One containment pair returned by [`Index::find_has_edges_between`]: a
/// shown row and an instance of a shown symbol that it holds (the edge's
/// witness, not necessarily a shown row).
///
/// Carries the parent's offset range because the consumer keeps the TIGHTEST
/// shown container per held instance, and both rows' layers because every
/// row leaving the index is leak-checked on every layer it was read through.
/// The symbols are the rows' own columns: no `symbols` row is read.
#[derive(diesel::Queryable, Debug, Clone)]
pub struct ContainmentEdge {
    pub parent_instance: i64,
    pub parent_symbol: i64,
    pub parent_offset_range: (std::ops::Bound<i32>, std::ops::Bound<i32>),
    pub parent_layer: i64,
    pub child_instance: i64,
    pub child_symbol: i64,
    pub child_layer: i64,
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
