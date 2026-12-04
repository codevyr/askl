//! Derive reads: a statement's instances read from its neighbour's, as
//! the children of given parents or the parents of given children.

use super::*;

/// What a probe found for the statement being derived, as an
/// [`InstanceSet`], sorted and deduplicated: the binds are part of the
/// SQL-cache key, so the same set must render the same way.
fn canonical_instance_set(within: &Set<SymbolInstanceId, Whole>) -> InstanceSet {
    InstanceSet::Ids(canonical_ids(within.iter()))
}

/// The ids a derive reads from, sorted and deduplicated (the binds are part
/// of the SQL-cache key; callers pass selection-order ids).
///
/// A cut neighbour is derived from as it is: what it holds or refers to is
/// read for the rows it has, and the derive's own limit says whether the
/// result is all of what those rows lead to.
fn derive_sources(from: &Operand<SymbolInstanceId>) -> Vec<SymbolInstanceId> {
    let ids = match from {
        Operand::Whole(set) => set.ids(),
        Operand::Cut(set) => set.legacy_cut_ids(),
    };
    canonical_ids(ids.iter().copied())
}

impl Index {
    /// Query child instance IDs directly from DB given parent instance IDs.
    ///
    /// `within` is what a probe already found for the statement being derived
    /// (see `ProbeFacts::resolved`): every instance the statement
    /// can have, at most the cap of them.  The derive then answers "which of
    /// THESE do the parents hold or refer to", in SQL, so it is bounded by
    /// what the statement is and not by what one neighbour reaches.  `None`
    /// when no probe resolved the statement: the read is the neighbour's
    /// whole side, under the limit.
    ///
    /// `edge` is the edge being derived along: containment if it accepts it,
    /// and the references that pass its test.  `traversal` is how the read walks
    /// from the parents (what an optional statement shows, or what it left
    /// out), with the outer-parent bound of its references read; `filter` is
    /// the derived statement's own predicate, on the children.
    ///
    /// The ids come back sorted, each once, and cut when a read hit its
    /// limit.
    pub async fn find_child_instance_ids(
        &self,
        parents: &Operand<SymbolInstanceId>,
        edge: Edge,
        traversal: &ChildTraversal,
        filter: &NodePredicate,
        within: Option<&Set<SymbolInstanceId, Whole>>,
        eph: &EphContext,
    ) -> Result<Operand<SymbolInstanceId>> {
        let within: Option<InstanceSet> = within.map(canonical_instance_set);
        // Canonical binds: callers pass selection-order ids; the SQL cache
        // keys on rendered binds, so sort+dedup for run-stable keys (see
        // find_edges_between).
        let source_ids = derive_sources(parents);
        let parent_ids: &[SymbolInstanceId] = &source_ids;

        let visible_ids = eph.visible_ids();
        let eph_ids: &[i64] = &visible_ids;
        // `read_cap == 0` disables the safety cap (matches probe cap 0 and
        // ResultBudget 0 = unlimited); see `ReadLimit::safety`.
        let read_limit = ReadLimit::of(eph);
        let mut all_ids: Vec<SymbolInstanceId> = Vec::new();
        // Discovery-capping signal: if any branch's read hit the safety
        // limit, the id set is truncated.  A downstream filter (applied by
        // `find_symbol_by_instance_id`, which re-reads these ids) can shrink
        // the survivors below the cap, so the by-id re-read alone cannot
        // re-detect the truncation — carry it out explicitly.
        let mut derive_capped = false;

        if edge.has() {
            let _span = tracing::info_span!(
                "find_child_instance_ids_has",
                source_count = parent_ids.len(),
                eph_count = eph_ids.len(),
            )
            .entered();
            let t0 = std::time::Instant::now();
            // The partitioned reads take the traversal without the
            // outer-parent bound (`ChildTraversal`): it is not a test on the
            // rows they join.
            let listing = traversal.traversal();
            let has_children_filtered =
                listing.constrains_has_children() || filter.constrains_derive_has_children();
            let results: Vec<(Symbol, SymbolInstance, Symbol, SymbolInstance, Object)> =
                if has_children_filtered {
                    self.cached_load_partitioned(eph, Some(read_limit), |vis| {
                        let mut q =
                            build_has_children_query(&InstanceSet::Ids(source_ids.clone()), vis);
                        if let Some(expr) = listing.compose_has_children(vis) {
                            q = q.filter(expr);
                        }
                        // M4: restrict the derived children to the receiver's
                        // own predicate (separate channel; see FilterLeaf).
                        if let Some(expr) = filter.compose_derive_has_children(vis) {
                            q = q.filter(expr);
                        }
                        if let Some(within) = &within {
                            q = q.filter(within.holds("contained_instances.id"));
                        }
                        q.limit(read_limit.get())
                    })
                    .await
                    .map_err(|e| anyhow::anyhow!("Failed to find has-child instance IDs: {}", e))?
                } else {
                    // Fast path: CTE-materialised source set (planner-hint fix).
                    self.cached_load_partitioned(eph, Some(read_limit), |vis| {
                        let candidates = has_children_candidates(source_ids.clone(), vis);
                        let mut children = build_has_children_query(
                            &InstanceSet::Of(candidates.name().clone()),
                            vis,
                        );
                        if let Some(within) = &within {
                            children = children.filter(within.holds("contained_instances.id"));
                        }
                        With::new(vec![candidates], children.limit(read_limit.get()))
                    })
                    .await
                    .map_err(|e| anyhow::anyhow!("Failed to find has-child instance IDs: {}", e))?
                };
            tracing::info!(
                elapsed_ms = t0.elapsed().as_millis() as u64,
                result_rows = results.len(),
                result_bytes = super::sql_cache::vec_weight(&results),
                "find_child_instance_ids (has) completed",
            );
            for (ps, pi, cs, ci, _) in &results {
                if is_eph_leak(ps.layer, eph_ids)
                    || is_eph_leak(pi.layer, eph_ids)
                    || is_eph_leak(cs.layer, eph_ids)
                    || is_eph_leak(ci.layer, eph_ids)
                {
                    tracing::error!(?eph_ids, "layer leak in find_child_instance_ids (has)");
                    anyhow::bail!("internal error: ephemeral layer isolation violation");
                }
            }
            derive_capped |= read_limit.is_cut(results.len());
            all_ids.extend(
                results
                    .iter()
                    .map(|(_, _, _, child_inst, _)| child_inst.instance_id()),
            );
        }

        if let Some(test) = edge.refs() {
            use super::relation::PROBE_OVERFLOW;

            let _span = tracing::info_span!(
                "find_child_instance_ids_refs",
                source_count = parent_ids.len(),
                eph_count = eph_ids.len(),
            )
            .entered();
            let t0 = std::time::Instant::now();

            // A REFERENCE IS READ ONCE, however many instances its target
            // has.  What comes out of this read is instances, and its limit
            // counts them: the references are read first, one row each (the
            // `referenced` step, the query the children family reads), then
            // the instances of the symbols they name, at most `read_limit`.
            //
            // It used to be one join, a row per reference AND per instance of
            // its target, with the limit on those rows.  `file("…/bt-bmc.c")
            // { }` refers 331 times to symbols with 812 instances between
            // them: 2,373 rows against a limit of 1,001, so a complete answer
            // was cut and called incomplete -- and which children survived
            // the cut was up to the plan.
            //
            // This is a probe's question, "which instances do these parents
            // refer to", asked with this statement's filters, and it is
            // bounded the way a probe role is: the references read have a
            // budget, and a read that ran past it says "capped" without
            // looking further.  Combined visibility for the same reason as
            // there: the two steps consult chain-visible rows (the second
            // reads instances the references do not join, and a listing's
            // outer-parent bound consults instances too,
            // [`Traversal::outer_parent`]).
            let vis = EphVisibility::combined(eph);
            let mut references =
                build_children_query(&InstanceSet::Ids(source_ids.clone()), test, &vis);
            if let Some(expr) = traversal.compose_children(&vis)? {
                references = references.filter(expr);
            }
            // M4: restrict the derived (ref) children to the receiver's own
            // predicate (canonical `symbols` is the child here).
            if let Some(expr) = filter.compose_derive_child(&vis) {
                references = references.filter(expr);
            }
            // Both steps stay within what the probe found: the references
            // read are those naming one of its symbols, so a parent that
            // refers to everything does not spend the budget on the rest.
            if let Some(within) = &within {
                references = references.filter(children_in_scope(within, &vis));
            }
            let referenced = Relation::new(
                "referenced",
                references.select(crate::schema_diesel::symbol_refs::to_symbol),
            );
            let referenced = match eph.read_cap() {
                0 => referenced,
                cap => referenced.bounded((cap * PROBE_ROLE_ROWS_PER_CAP) as i64),
            };
            let mut instances =
                build_current_id_query(&vis).filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                    &referenced.name().holds("symbols.id", "to_symbol"),
                ));
            if let Some(complete) = referenced.complete_sql() {
                instances =
                    instances.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&complete));
            }
            if let Some(within) = &within {
                instances = instances.filter(within.holds("symbol_instances.id"));
            }
            let results: std::sync::Arc<Vec<i64>> = self
                .cached_load_limited(
                    read_limit,
                    With::new(vec![referenced], instances.limit(read_limit.get()))
                        .or_overflow_row(format!("{PROBE_OVERFLOW}::bigint")),
                )
                .await
                .map_err(|e| anyhow::anyhow!("Failed to find ref-child instance IDs: {}", e))?;
            let overflowed = results.contains(&PROBE_OVERFLOW);
            tracing::info!(
                elapsed_ms = t0.elapsed().as_millis() as u64,
                result_rows = results.len(),
                overflowed,
                "find_child_instance_ids (refs) completed",
            );
            derive_capped |= overflowed || read_limit.is_cut(results.len());
            all_ids.extend(SymbolInstanceId::all(
                results.iter().copied().filter(|id| *id != PROBE_OVERFLOW),
            ));
        }

        Ok(Operand::canonical(all_ids, derive_capped))
    }

    /// Query parent instance IDs directly from DB given child instance IDs;
    /// `traversal` and `filter` as in [`Self::find_child_instance_ids`].
    pub async fn find_parent_instance_ids(
        &self,
        children: &Operand<SymbolInstanceId>,
        edge: Edge,
        traversal: &Traversal,
        filter: &NodePredicate,
        within: Option<&Set<SymbolInstanceId, Whole>>,
        eph: &EphContext,
    ) -> Result<Operand<SymbolInstanceId>> {
        // See `find_child_instance_ids`: what a probe found for the statement
        // being derived, when one did.
        let within: Option<InstanceSet> = within.map(canonical_instance_set);
        // Canonical binds: callers pass selection-order ids; the SQL cache
        // keys on rendered binds, so sort+dedup for run-stable keys.
        let source_ids = derive_sources(children);
        let child_ids: &[SymbolInstanceId] = &source_ids;
        let sources = InstanceSet::Ids(source_ids.clone());

        let visible_ids = eph.visible_ids();
        let eph_ids: &[i64] = &visible_ids;
        // `read_cap == 0` disables the safety cap (matches probe cap 0 and
        // ResultBudget 0 = unlimited); see `ReadLimit::safety`.
        let read_limit = ReadLimit::of(eph);
        let mut all_ids: Vec<SymbolInstanceId> = Vec::new();
        // See `find_child_instance_ids`: carry the truncation signal out because
        // a downstream filter can hide it from the by-id re-read.
        let mut derive_capped = false;

        if let Some(test) = edge.refs() {
            let _span = tracing::info_span!(
                "find_parent_instance_ids_refs",
                source_count = child_ids.len(),
                eph_count = eph_ids.len(),
            )
            .entered();
            let t0 = std::time::Instant::now();
            let results: Vec<(SymbolRef, SymbolInstance)> = self
                .cached_load_partitioned(eph, Some(read_limit), |vis| {
                    // The instances named, not their symbols bound: this
                    // caller holds ids only, and bound symbols planned worse
                    // here (`references_to.rs`, `build_parents_query`).
                    let mut q = build_parents_query((&sources).into(), test, vis);
                    if let Some(expr) = traversal.compose_parents(vis) {
                        q = q.filter(expr);
                    }
                    // M4: restrict the derived (ref) parents to the receiver's
                    // own predicate (`parent_symbols` alias).
                    if let Some(expr) = filter.compose_derive_parent(vis) {
                        q = q.filter(expr);
                    }
                    if let Some(within) = &within {
                        q = q.filter(within.holds("parent_decls.id"));
                    }
                    q.limit(read_limit.get())
                })
                .await
                .map_err(|e| anyhow::anyhow!("Failed to find ref-parent instance IDs: {}", e))?;
            tracing::info!(
                elapsed_ms = t0.elapsed().as_millis() as u64,
                result_rows = results.len(),
                result_bytes = super::sql_cache::vec_weight(&results),
                "find_parent_instance_ids (refs) completed",
            );
            // This caller only ever wanted the enclosing instances, so the
            // narrowed query serves it directly; the referenced symbol's rows
            // it used to carry (and leak-check) were never read.
            for (sr, parent_inst) in &results {
                if is_eph_leak(sr.layer, eph_ids) || is_eph_leak(parent_inst.layer, eph_ids) {
                    tracing::error!(?eph_ids, "layer leak in find_parent_instance_ids (refs)");
                    anyhow::bail!("internal error: ephemeral layer isolation violation");
                }
            }
            derive_capped |= read_limit.is_cut(results.len());
            all_ids.extend(
                results
                    .iter()
                    .map(|(_, parent_inst)| parent_inst.instance_id()),
            );
        }

        if edge.has() {
            let _span = tracing::info_span!(
                "find_parent_instance_ids_has",
                source_count = child_ids.len(),
                eph_count = eph_ids.len(),
            )
            .entered();
            let t0 = std::time::Instant::now();
            let results: Vec<(Symbol, SymbolInstance, Symbol, SymbolInstance)> = self
                .cached_load_partitioned(eph, Some(read_limit), |vis| {
                    let mut q = build_has_parents_query(source_ids.clone(), vis);
                    if let Some(expr) = traversal.compose_has_parents(vis) {
                        q = q.filter(expr);
                    }
                    // M4: restrict the derived containers to the receiver's own
                    // predicate (`container_symbols` alias).
                    if let Some(expr) = filter.compose_derive_has_parents(vis) {
                        q = q.filter(expr);
                    }
                    if let Some(within) = &within {
                        q = q.filter(within.holds("container_instances.id"));
                    }
                    q.limit(read_limit.get())
                })
                .await
                .map_err(|e| anyhow::anyhow!("Failed to find has-parent instance IDs: {}", e))?;
            tracing::info!(
                elapsed_ms = t0.elapsed().as_millis() as u64,
                result_rows = results.len(),
                result_bytes = super::sql_cache::vec_weight(&results),
                "find_parent_instance_ids (has) completed",
            );
            for (cs, ci, ps, pi) in &results {
                if is_eph_leak(cs.layer, eph_ids)
                    || is_eph_leak(ci.layer, eph_ids)
                    || is_eph_leak(ps.layer, eph_ids)
                    || is_eph_leak(pi.layer, eph_ids)
                {
                    tracing::error!(?eph_ids, "layer leak in find_parent_instance_ids (has)");
                    anyhow::bail!("internal error: ephemeral layer isolation violation");
                }
            }
            derive_capped |= read_limit.is_cut(results.len());
            all_ids.extend(
                results
                    .iter()
                    .map(|(_, _, _, container_inst)| container_inst.instance_id()),
            );
        }

        Ok(Operand::canonical(all_ids, derive_capped))
    }
}
