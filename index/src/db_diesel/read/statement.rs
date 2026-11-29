//! A statement's own read, `find_symbol`: its scope context, the
//! family it reads, and the filters it resolves to ids first.

use super::*;

// ============================================================================
// Scope context — controls parent/children query scoping in find_symbol
// ============================================================================

/// Controls how parent/children queries are scoped in `find_symbol`.
#[derive(Clone)]
pub enum ScopeContext {
    /// Filter by known IDs and/or a composite filter.
    /// - ids only (selected instances) → fast eq_any filter
    /// - filter only (unselected, fallback) → resolve to IDs via CurrentQuery
    /// - both (partial selection) → resolve filter + union with known IDs
    Scope {
        ids: Vec<i64>,
        filter: Option<CompositeFilter>,
        /// Every neighbour statement on this side is in the scope, by its
        /// rows (`ids`) or by its predicate (`filter`).  A family read to its
        /// end against such a scope is then silent about a row only if the
        /// row relates to none of them.  False when some neighbour is left
        /// out (a bare child that will be derived later, or a scope made of
        /// the participants of one notification): the family then speaks
        /// only for the rows in `ids`.
        whole_side: bool,
    },
    /// No neighbour statement on this side at all, so nothing can consume
    /// this neighbourhood: not the display path, and not `constrain_by_*`,
    /// which needs a neighbour to constrain against.
    Absent,
    /// A neighbour statement exists but will compute the relationship from
    /// ITS side, so this side defers.  `constrain_by_*` accepts evidence
    /// from either end, and the deferral is provably one-sided: a conditioned
    /// child puts its parent's children-scope in `Scope`, never here.
    Deferred,
    /// Run the query without any scope constraint.
    Unscoped,
}

impl ScopeContext {
    /// True for a composition-driven scope (`A { B }`), where the query's rows
    /// feed a Rust-side intersection and so must NOT be budget-bounded.
    /// `Skip`/`Unscoped` are display-only neighbourhoods, safe to bound.
    pub fn is_scope(&self) -> bool {
        matches!(self, ScopeContext::Scope { .. })
    }
}

/// Which neighbourhood families one side of a statement can actually feed.
///
/// A neighbourhood is read by `constrain_by_parent`/`constrain_by_child`, and
/// those consult the REFS families only when the relationship carries REFS and
/// the containment families only when it carries HAS.  So `mod("x") { has func
/// }` never looks at a REFS family, and fetching one is work whose every row
/// is discarded -- 10.9 s of it on the real index.
///
/// Display does not change the answer: an edge between two nodes that are both
/// in the result is rediscovered by `find_edges_between` and
/// `find_has_edges_between`, which ask about the answer rather than about a
/// statement's neighbourhood.
///
/// `listing` narrows a family the same way: a family holds what the statements
/// that read it can list.  When every reader is a bare `{ }` -- which lists
/// under its traversal mode and nothing else -- the family is read under that
/// mode's filter, so a symbol the listing leaves out for what it is (a folded
/// one, by default) is not fetched and does not count towards the read's
/// limit.  Without it `"EXPORT_SYMBOL_GPL" { }` on the kernel read 800 hidden
/// rows to list one, and reported the one as an incomplete answer.  `None`
/// when some reader selects by a predicate of its own: a named child is found
/// behind a fold, so its evidence must not be filtered.
///
/// `refs` narrows a reference family a third way: by the test of the edge
/// that reads it ([`RefTest`]).  A family read for `calls` holds the calls,
/// its limit counts calls, and the selection records the test it was read
/// under (`ReferenceRead`), because the family is whole for that test only.
/// `None` when no reader consumes references at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FamilyDemand {
    pub refs: Option<RefTest>,
    pub has: bool,
    pub listing: Option<TraversalMode>,
}

impl FamilyDemand {
    /// Everything — the conservative default for callers with no statement
    /// context (tests, direct index use).
    pub fn both() -> Self {
        Self::of(Edge::ALL)
    }

    /// What an edge consumes: containment if it accepts it, and the
    /// references that pass its test.
    pub fn of(edge: Edge) -> Self {
        Self {
            refs: edge.refs(),
            has: edge.has(),
            listing: None,
        }
    }
}

impl Default for FamilyDemand {
    fn default() -> Self {
        Self::both()
    }
}

/// What each side of a statement can consume; see [`FamilyDemand`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FamilyDemands {
    pub parent: FamilyDemand,
    pub children: FamilyDemand,
}

/// Constrains scope resolution to instances reachable via references.
enum ScopeRole {
    /// Resolved instances must be children of these parent IDs.
    Children(Vec<i64>),
    /// Resolved instances must be parents of these child IDs.
    Parents(Vec<i64>),
}

/// REFS semi-join: rows whose instance is a CHILD (callee) of any of the
/// given parent instances.  Used by scope resolution.
///
/// What it yields is a SCOPE, a pre-filter for a side read that attributes
/// each reference itself: a looser test here could widen that scope and not
/// change an answer, which is why no test fails if this site alone forgets
/// the relation rule.  It reads the shared definition all the same, so there
/// is one.
fn refs_children_of_expr(
    parents: &InstanceSet,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::Bool> {
    EphSqlFragment::<diesel::sql_types::Bool>::builder()
        .sql(format!(
            "symbol_instances.id IN (\
                SELECT si.id FROM index.symbol_refs sr \
                JOIN index.symbol_instances si ON si.symbol = sr.to_symbol \
                JOIN index.symbol_instances pd ON pd.object_id = sr.from_object \
                  AND {} \
                WHERE ",
            belongs_to("sr", "pd")
        ))
        .eph_visibility("sr.layer", vis)
        .sql(" AND ")
        .eph_visibility("si.layer", vis)
        .sql(" AND ")
        .eph_visibility("pd.layer", vis)
        .sql(" AND ")
        .in_set("pd.id", parents)
        .sql(")")
        .build()
}

/// REFS semi-join: rows whose instance is a PARENT (caller) of any of the
/// given child instances.  Used by scope resolution; a pre-filter, as
/// [`refs_children_of_expr`] is.
fn refs_parents_of_expr(
    children: &InstanceSet,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::Bool> {
    EphSqlFragment::<diesel::sql_types::Bool>::builder()
        .sql(format!(
            "symbol_instances.id IN (\
                SELECT pd.id FROM index.symbol_refs sr \
                JOIN index.symbol_instances pd ON pd.object_id = sr.from_object \
                  AND {} \
                JOIN index.symbol_instances si ON si.symbol = sr.to_symbol \
                WHERE ",
            belongs_to("sr", "pd")
        ))
        .eph_visibility("sr.layer", vis)
        .sql(" AND ")
        .eph_visibility("si.layer", vis)
        .sql(" AND ")
        .eph_visibility("pd.layer", vis)
        .sql(" AND ")
        .in_set("si.id", children)
        .sql(")")
        .build()
}

/// Resolve a CompositeFilter to instance IDs by running a CurrentQuery.
///
/// Runs in Combined (legacy-visibility) mode through the SQL cache: the
/// ScopeRole reference-subqueries below consult chain-visible rows, so the
/// persistent/eph partition union would not equal the legacy result.  The
/// query is still cached — chain binds are part of the key.
impl Index {
    async fn resolve_filter_to_ids(
        &self,
        filter: &CompositeFilter,
        role: Option<&ScopeRole>,
        eph: &EphContext,
    ) -> Result<(Vec<i64>, bool)> {
        let _span =
            tracing::info_span!("resolve_filter_to_ids", has_chain = eph.has_chain()).entered();
        let t0 = std::time::Instant::now();

        let vis = EphVisibility::combined(eph);
        let mut query = build_current_query(&vis);
        if let Some(expr) = filter.compose_current(&vis) {
            query = query.filter(expr);
        }

        // Add reference-based constraint when resolving scoped filters.
        match role {
            Some(ScopeRole::Children(parent_ids)) if !parent_ids.is_empty() => {
                query = query.filter(refs_children_of_expr(
                    &InstanceSet::Ids(parent_ids.clone()),
                    &vis,
                ));
            }
            Some(ScopeRole::Parents(child_ids)) if !child_ids.is_empty() => {
                query = query.filter(refs_parents_of_expr(
                    &InstanceSet::Ids(child_ids.clone()),
                    &vis,
                ));
            }
            _ => {}
        }

        let limit: i64 = match eph.read_cap() {
            0 => i64::MAX,
            c => c as i64 + 1,
        };
        let query = query.limit(limit);
        let results: std::sync::Arc<Vec<(Symbol, SymbolInstance, Object, Project)>> = self
            .cached_load_limited(limit, query)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to resolve filter to IDs: {}", e))?;
        // A scope that filled its limit is not all of the neighbour: whatever
        // is read against it cannot prove a row unrelated.  Say so.
        let cut = results.len() as i64 >= limit;
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            result_rows = results.len(),
            result_bytes = super::sql_cache::vec_weight(results.as_ref()),
            "resolve_filter_to_ids completed",
        );
        let mut ids: Vec<i64> = results.iter().map(|(_, inst, _, _)| inst.id).collect();
        ids.sort_unstable();
        ids.dedup();
        Ok((ids, cut))
    }

    /// Resolve a Scope's fields into a set of instance IDs for filtering, and
    /// whether the resolution was cut by the read limit.
    async fn resolve_scope_ids(
        &self,
        ids: &[i64],
        filter: &Option<CompositeFilter>,
        role: Option<&ScopeRole>,
        eph: &EphContext,
    ) -> Result<(Vec<i64>, bool)> {
        let mut all_ids = ids.to_vec();
        let mut cut = false;
        if let Some(ref f) = filter {
            let (resolved, resolved_cut) = self.resolve_filter_to_ids(f, role, eph).await?;
            cut = resolved_cut;
            all_ids.extend(resolved);
        }
        all_ids.sort_unstable();
        all_ids.dedup();
        Ok((all_ids, cut))
    }
}

impl Index {
    pub async fn find_symbol(
        &self,
        filter: &CompositeFilter,
        parent_scope: ScopeContext,
        children_scope: ScopeContext,
        demands: FamilyDemands,
        eph: &EphContext,
    ) -> Result<super::selection::Checked<Selection>> {
        let visible_ids = eph.visible_ids();
        let eph_ids: &[i64] = &visible_ids;
        use crate::schema_diesel::*;

        // One chain-dependence decision for the whole statement's filter
        // tree (conservative: any chain-dependent leaf demotes every
        // sub-query to the Combined fallback — correctness-neutral, minor
        // sharing loss, simple plumbing).
        let chain_dependent = filter.is_chain_dependent();

        // Two independent bounds, combined into one effective limit:
        //
        //  * `leaf_limit` — the RESULT BUDGET (cap × 8 rows, from the request
        //    limit).  Shapes the answer and drives the "result budget"
        //    truncation warning via `budget_bounded`.  Suppressed for a composed
        //    statement (a `Scope` on either side): its rows feed a Rust-side
        //    intersection, and truncating BELOW the resolved set would drop
        //    valid results.  Unchanged from before this work.
        //
        //  * `safety_limit` = `read_cap + 1` — the SAFETY cap (P1: no read
        //    returns too much data, at any level).  ALWAYS applied, composed
        //    reads included, because a resolved set is ≤ `read_cap` by
        //    construction, so the safety cap never truncates a legitimate
        //    constraint — only a read the intersection could not have used
        //    soundly anyway.  `read_cap == 0` disables it (matches probe cap 0
        //    and ResultBudget 0 = unlimited).
        //
        // The effective limit is the tighter of the two: `leaf_limit` for a bare
        // statement, the safety cap for a composed one.
        let leaf_limit: Option<i64> = if parent_scope.is_scope() || children_scope.is_scope() {
            None
        } else {
            eph.result_budget().leaf_limit()
        };
        let safety_limit: i64 = match eph.read_cap() {
            0 => i64::MAX,
            c => c as i64 + 1,
        };
        let read_limit: i64 = leaf_limit.map_or(safety_limit, |b| b.min(safety_limit));

        let current = {
            let _select_current: tracing::span::EnteredSpan =
                tracing::info_span!("select_current", eph_count = eph_ids.len()).entered();
            let t0 = std::time::Instant::now();

            let rows: Vec<(Symbol, SymbolInstance, Object, Project)> = self
                .cached_load_partitioned(eph, chain_dependent, Some(read_limit), |vis| {
                    let mut q = build_current_query(vis);
                    if let Some(expr) = filter.compose_current(vis) {
                        q = q.filter(expr);
                    }
                    q.filter(vis.guard()).limit(read_limit)
                })
                .await
                .map_err(|e| anyhow::anyhow!("Failed to load symbols: {}", e))?;
            tracing::info!(
                elapsed_ms = t0.elapsed().as_millis() as u64,
                result_rows = rows.len(),
                result_bytes = super::sql_cache::vec_weight(&rows),
                "select_current completed",
            );
            rows
        };

        // Use the IDs that survived current's filters (type, name, etc.)
        // so that parents/children queries don't process instances that
        // current excluded.  Sorted: SQL result order is plan-dependent and
        // these ids become rendered binds in downstream cache keys.
        let mut current_instance_ids: Vec<i64> =
            current.iter().map(|(_, inst, _, _)| inst.id).collect();
        current_instance_ids.sort_unstable();
        current_instance_ids.dedup();

        // What each family was read against, and whether that scope was
        // itself cut; `None` for a family nobody read.  Turned into the
        // selection's `FamilyReads` once the row counts are known.
        let mut parents_within: Option<(Within, bool)> = None;
        let parents = match (demands.parent.refs, &parent_scope) {
            (None, _) => vec![],
            (_, ScopeContext::Absent | ScopeContext::Deferred) => vec![],
            (Some(test), ScopeContext::Unscoped) => {
                let _parents_span: tracing::span::EnteredSpan = tracing::info_span!(
                    "select_parents",
                    scope = "unscoped",
                    source_count = current_instance_ids.len(),
                    eph_count = eph_ids.len(),
                )
                .entered();
                let t0 = std::time::Instant::now();
                let rows: Vec<(SymbolRef, SymbolInstance)> = self
                    .cached_load_partitioned(eph, chain_dependent, Some(read_limit), |vis| {
                        let mut q = build_parents_query(current_instance_ids.clone(), test, vis);
                        if let Some(expr) = filter.compose_parents(vis) {
                            q = q.filter(expr);
                        }
                        q.filter(vis.guard()).limit(read_limit)
                    })
                    .await
                    .map_err(|e| anyhow::anyhow!("Failed to load symbol references: {}", e))?;
                tracing::info!(
                    elapsed_ms = t0.elapsed().as_millis() as u64,
                    result_rows = rows.len(),
                    result_bytes = super::sql_cache::vec_weight(&rows),
                    "select_parents completed",
                );
                parents_within = Some((Within::Everything, false));
                rows
            }
            (
                Some(test),
                ScopeContext::Scope {
                    ids,
                    filter: scope_filter,
                    whole_side,
                },
            ) => {
                let _parents_span: tracing::span::EnteredSpan = tracing::info_span!(
                    "select_parents",
                    scope = "scoped",
                    source_count = current_instance_ids.len(),
                    eph_count = eph_ids.len(),
                )
                .entered();
                let t0 = std::time::Instant::now();

                let role = ScopeRole::Parents(current_instance_ids.clone());
                let (scope_ids, scope_cut) = self
                    .resolve_scope_ids(ids, scope_filter, Some(&role), eph)
                    .await?;
                parents_within = Some((
                    if *whole_side {
                        Within::Everything
                    } else {
                        Within::Ids(scope_ids.clone())
                    },
                    scope_cut,
                ));

                let rows: Vec<(SymbolRef, SymbolInstance)> = self
                    .cached_load_partitioned(eph, chain_dependent, Some(read_limit), |vis| {
                        let mut q = build_parents_query(current_instance_ids.clone(), test, vis);
                        if let Some(expr) = filter.compose_parents(vis) {
                            q = q.filter(expr);
                        }
                        // Always apply scope filter. When scope_ids is empty,
                        // eq_any([]) correctly returns zero rows (scope
                        // specified but matched nothing).
                        let parent_decls = PARENT_DECLS_ALIAS;
                        q = q.filter(
                            parent_decls
                                .field(symbol_instances::dsl::id)
                                .eq_any(scope_ids.clone()),
                        );
                        q.filter(vis.guard()).limit(read_limit)
                    })
                    .await
                    .map_err(|e| anyhow::anyhow!("Failed to load symbol references: {}", e))?;
                tracing::info!(
                    elapsed_ms = t0.elapsed().as_millis() as u64,
                    result_rows = rows.len(),
                    result_bytes = super::sql_cache::vec_weight(&rows),
                    "select_parents completed",
                );
                rows
            }
        };

        // What the readers of the children families list; see `FamilyDemand`.
        let children_listing: Option<CompositeFilter> = demands
            .children
            .listing
            .map(|mode| CompositeFilter::leaf(DirectOnlyMixin::new(mode)));

        // The neighbour the children family is read against: `None` when no
        // one reads the family, `Some(None)` for every neighbour there is,
        // `Some(Some(_))` for the instances a neighbour statement holds.
        let mut children_scope_cut = false;
        let children_whole_side = matches!(
            children_scope,
            ScopeContext::Scope {
                whole_side: true,
                ..
            }
        );
        let children_within: Option<Option<InstanceSet>> = match &children_scope {
            _ if demands.children.refs.is_none() => None,
            ScopeContext::Absent | ScopeContext::Deferred => None,
            ScopeContext::Unscoped => Some(None),
            ScopeContext::Scope {
                ids,
                filter: scope_filter,
                ..
            } => {
                let role = ScopeRole::Children(current_instance_ids.clone());
                let (scope_ids, scope_cut) = self
                    .resolve_scope_ids(ids, scope_filter, Some(&role), eph)
                    .await?;
                children_scope_cut = scope_cut;
                Some(Some(InstanceSet::Ids(scope_ids)))
            }
        };

        // One row per reference (see `ChildSelectionTuple`), so the limit
        // counts what `current` refers to and not how many instances the
        // symbols referred to happen to have.
        let children: Vec<(Symbol, Symbol, SymbolInstance, SymbolRef, Object)> =
            match (&children_within, demands.children.refs) {
                (None, _) | (_, None) => vec![],
                (Some(within), Some(test)) => {
                    let _select_children: tracing::span::EnteredSpan = tracing::info_span!(
                        "select_children",
                        scope = if within.is_some() {
                            "scoped"
                        } else {
                            "unscoped"
                        },
                        source_count = current_instance_ids.len(),
                        eph_count = eph_ids.len(),
                    )
                    .entered();
                    let t0 = std::time::Instant::now();
                    let sources = InstanceSet::Ids(current_instance_ids.clone());
                    let rows = self
                        .cached_load_partitioned(eph, chain_dependent, Some(read_limit), |vis| {
                            let mut q = build_children_query(&sources, test, vis);
                            if let Some(expr) = filter.compose_children(vis) {
                                q = q.filter(expr);
                            }
                            if let Some(expr) = children_listing
                                .as_ref()
                                .and_then(|l| l.compose_children(vis))
                            {
                                q = q.filter(expr);
                            }
                            // A scope is always applied: an empty one
                            // correctly returns zero rows (specified, and it
                            // matched nothing).
                            if let Some(scope) = within {
                                q = q.filter(children_in_scope(scope, vis));
                            }
                            q.filter(vis.guard()).limit(read_limit)
                        })
                        .await
                        .map_err(|e| anyhow::anyhow!("Failed to load symbol references: {}", e))?;
                    tracing::info!(
                        elapsed_ms = t0.elapsed().as_millis() as u64,
                        result_rows = rows.len(),
                        result_bytes = super::sql_cache::vec_weight(&rows),
                        "select_children completed",
                    );
                    rows
                }
            };

        // The instance each of those references ends on.
        let child_targets: HashMap<i64, SymbolInstance> = match &children_within {
            Some(within) if !children.is_empty() => {
                let mut referred: Vec<i64> = children.iter().map(|(_, sym, ..)| sym.id).collect();
                referred.sort_unstable();
                referred.dedup();
                self.reference_targets(referred, within.as_ref(), eph)
                    .await?
            }
            _ => HashMap::new(),
        };

        // Scope the containment families by an ids-only neighbour scope —
        // the probe-resolved / computed-selection case.  This is what keeps
        // a broad container's has-family from materialising its entire
        // containment neighbourhood (measured 214k rows / 142MB) when the
        // neighbour is already known to a small id set.  Predicate scopes
        // and `Deferred`/`Unscoped` keep the unconstrained behaviour: the
        // refs-deferral contract does not extend to containment, because the
        // deferring side cannot know the neighbour will produce the same
        // containment rows.
        let has_parent_scope_ids: Option<Vec<i64>> = match &parent_scope {
            ScopeContext::Scope {
                ids, filter: None, ..
            } => Some(ids.clone()),
            _ => None,
        };
        let has_children_scope_ids: Option<Vec<i64>> = match &children_scope {
            ScopeContext::Scope {
                ids, filter: None, ..
            } => Some(ids.clone()),
            _ => None,
        };
        let parent_whole_side = matches!(
            parent_scope,
            ScopeContext::Scope {
                whole_side: true,
                ..
            }
        );

        // A containment family is read by exactly two things: `constrain_by_*`,
        // which needs a neighbour statement to constrain against, and -- until
        // `find_has_edges_between` -- the display path.  Now that the graph's
        // containment comes from asking about the answer's own nodes, a side
        // with NO neighbour statement has no reader at all, so the query is
        // not worth issuing: bare `mod("amdgpu")` spent 2.5 s fetching 178,807
        // rows for a family nobody looked at.
        //
        // `Deferred` is deliberately NOT included.  It means a neighbour
        // exists and will compute the relationship from its side, which is
        // sound for references because `constrain_by_*` accepts either end's
        // evidence -- but the deferring side cannot know the neighbour
        // produces the same CONTAINMENT rows, so containment still
        // materialises there.
        let has_parents = if !demands.parent.has || matches!(parent_scope, ScopeContext::Absent) {
            vec![]
        } else {
            let _has_parents_span: tracing::span::EnteredSpan = tracing::info_span!(
                "select_has_parents",
                source_count = current_instance_ids.len(),
                eph_count = eph_ids.len(),
            )
            .entered();
            let t0 = std::time::Instant::now();

            let rows: Vec<(Symbol, SymbolInstance, Symbol, SymbolInstance)> = self
                .cached_load_partitioned(eph, chain_dependent, Some(read_limit), |vis| {
                    let mut q = build_has_parents_query(current_instance_ids.clone(), vis);
                    if let Some(expr) = filter.compose_has_parents(vis) {
                        q = q.filter(expr);
                    }
                    if let Some(scope_ids) = &has_parent_scope_ids {
                        let container_instance = CONTAINER_INSTANCE_ALIAS;
                        q = q.filter(
                            container_instance
                                .field(symbol_instances::dsl::id)
                                .eq_any(scope_ids.clone()),
                        );
                    }
                    q.filter(vis.guard()).limit(read_limit)
                })
                .await
                .map_err(|e| anyhow::anyhow!("Failed to load containment parents: {}", e))?;
            tracing::info!(
                elapsed_ms = t0.elapsed().as_millis() as u64,
                result_rows = rows.len(),
                result_bytes = super::sql_cache::vec_weight(&rows),
                "select_has_parents completed",
            );
            rows
        };

        let has_children = if !demands.children.has
            || matches!(children_scope, ScopeContext::Absent)
        {
            vec![]
        } else {
            let source_count = current_instance_ids.len();
            let _has_children_span: tracing::span::EnteredSpan = tracing::info_span!(
                "select_has_children",
                source_count = source_count,
                eph_count = eph_ids.len(),
            )
            .entered();
            let t0 = std::time::Instant::now();

            let has_children_filtered =
                filter.constrains_has_children() || children_listing.is_some();
            let contained_scope = |q: super::mixins::HasChildrenQuery<'static>| {
                let contained_instance = super::mixins::CONTAINED_INSTANCE_ALIAS;
                match &has_children_scope_ids {
                    Some(scope_ids) => q.filter(
                        contained_instance
                            .field(symbol_instances::dsl::id)
                            .eq_any(scope_ids.clone()),
                    ),
                    None => q,
                }
            };
            let rows: Vec<(Symbol, SymbolInstance, Symbol, SymbolInstance, Object)> =
                if has_children_filtered {
                    self.cached_load_partitioned(eph, chain_dependent, Some(read_limit), |vis| {
                        let mut q = build_has_children_query(
                            &InstanceSet::Ids(current_instance_ids.clone()),
                            vis,
                        );
                        if let Some(expr) = filter.compose_has_children(vis) {
                            q = q.filter(expr);
                        }
                        if let Some(expr) = children_listing
                            .as_ref()
                            .and_then(|l| l.compose_has_children(vis))
                        {
                            q = q.filter(expr);
                        }
                        contained_scope(q).filter(vis.guard()).limit(read_limit)
                    })
                    .await
                    .map_err(|e| anyhow::anyhow!("Failed to load containment children: {}", e))?
                } else {
                    // Fast path: CTE-materialised source set (planner-hint fix).
                    self.cached_load_partitioned(eph, chain_dependent, Some(read_limit), |vis| {
                        let candidates = has_children_candidates(current_instance_ids.clone(), vis);
                        let children = build_has_children_query(
                            &InstanceSet::Of(candidates.name().clone()),
                            vis,
                        );
                        With::new(
                            vec![candidates],
                            contained_scope(children)
                                .filter(vis.guard())
                                .limit(read_limit),
                        )
                    })
                    .await
                    .map_err(|e| anyhow::anyhow!("Failed to load containment children: {}", e))?
                };
            tracing::info!(
                elapsed_ms = t0.elapsed().as_millis() as u64,
                result_rows = rows.len(),
                result_bytes = super::sql_cache::vec_weight(&rows),
                "select_has_children completed",
            );
            rows
        };

        // `current` is what becomes the answer, so a `current` that filled its
        // LIMIT means symbols the user asked for were dropped: flag the
        // selection and let the owning command warn.  Budget truncation is
        // acceptable, silent budget truncation is not.
        //
        // The neighbourhood families are deliberately NOT consulted, though
        // they carry the same LIMIT.  They are bounded only for a statement
        // nobody composes with (`stage_read` clears the budget otherwise), so
        // their rows reach the user in exactly one way: an edge between two
        // nodes that are BOTH in the result, which `collect_ref_edges` also
        // discovers independently through the unbounded `find_edges_between`.
        // Warning on them reported "may be incomplete" for answers that were
        // complete — `"i915_ggtt"` returns one symbol while its parents family
        // runs to 2540 rows — which is how a truncation warning gets trained
        // out of a user's attention.
        let budget_bounded = leaf_limit.is_some_and(|l| current.len() >= l as usize);

        // A LIMIT THAT CUT A READ DISQUALIFIES THAT READ AND NOTHING ELSE.
        //
        // `capped` says this statement's OWN rows were cut, and nothing more:
        // the selection is then a subset of what the statement means, so it
        // must not narrow a neighbour (see `SelectorState::constrain_selection`).
        // It uses `read_limit`, the bound actually applied, so it fires for the
        // safety cap (composed reads) and for the budget (bare reads) alike.
        //
        // A family that filled its limit is evidence that stops short.  It can
        // still keep a row (a row it holds is a true row), but it can no
        // longer prove one unrelated, and that is all it loses: the family is
        // recorded `Cut` and the statement stays whole.  It used to make the
        // statement capped, which reported a fully read name as "too many
        // results" and left it un-narrowed.
        let hit = |n: usize| n as i64 >= read_limit;
        let capped = hit(current.len());

        let sorted = |mut ids: Vec<i64>| {
            ids.sort_unstable();
            ids.dedup();
            ids
        };
        let read_of = |rows: usize, within: Option<(Within, bool)>| match within {
            None => FamilyRead::Unread,
            Some((_, true)) => FamilyRead::Cut,
            Some((within, false)) => FamilyRead::of_read(rows, read_limit, within),
        };
        let has_within = |read: bool, scope_ids: &Option<Vec<i64>>, whole_side: bool| {
            read.then(|| match scope_ids {
                Some(ids) if !whole_side => (Within::Ids(sorted(ids.clone())), false),
                _ => (Within::Everything, false),
            })
        };
        // A reference family is whole for the test it was read under and no
        // other; one nobody read has no test and says nothing.
        let read_under = |read: FamilyRead, test: Option<RefTest>| match test {
            Some(test) => ReferenceRead::under(read, test),
            None => read.into(),
        };
        let families = FamilyReads {
            parents: read_under(
                read_of(
                    parents.len(),
                    parents_within.map(|(within, cut)| match within {
                        Within::Ids(ids) => (Within::Ids(sorted(ids)), cut),
                        everything => (everything, cut),
                    }),
                ),
                demands.parent.refs,
            ),
            children: read_under(
                read_of(
                    children.len(),
                    children_within.as_ref().map(|within| match within {
                        Some(InstanceSet::Ids(ids)) if !children_whole_side => {
                            (Within::Ids(sorted(ids.clone())), children_scope_cut)
                        }
                        _ => (Within::Everything, children_scope_cut),
                    }),
                ),
                demands.children.refs,
            ),
            has_parents: read_of(
                has_parents.len(),
                has_within(
                    demands.parent.has && !matches!(parent_scope, ScopeContext::Absent),
                    &has_parent_scope_ids,
                    parent_whole_side,
                ),
            ),
            has_children: read_of(
                has_children.len(),
                has_within(
                    demands.children.has && !matches!(children_scope, ScopeContext::Absent),
                    &has_children_scope_ids,
                    children_whole_side,
                ),
            ),
        };

        let selection: Result<Selection> = {
            let _collect_span: tracing::span::EnteredSpan =
                tracing::debug_span!("collect").entered();

            // Rebuild the target side of each reference from `current`.  The
            // parents query is filtered by `to_symbol ∈ symbols(source_ids)`,
            // and `source_ids` are `current`'s instances, so every referenced
            // symbol is one we already hold — no query, no fan-out.
            //
            // Which instance a reference terminates on is a genuine choice
            // (a symbol declared in five headers has five), and every
            // candidate is in the result by construction.  Prefer the
            // definition, then the lowest id, so the same query draws the
            // same edge twice running; the old join left it to whichever row
            // the planner happened to return first.
            let mut target: HashMap<i64, (Symbol, SymbolInstance)> = HashMap::new();
            for (sym, inst, _, _) in &current {
                match target.entry(sym.id) {
                    std::collections::hash_map::Entry::Vacant(slot) => {
                        slot.insert((sym.clone(), inst.clone()));
                    }
                    std::collections::hash_map::Entry::Occupied(mut slot) => {
                        let best = &slot.get().1;
                        let better = (
                            inst.instance_type == INSTANCE_TYPE_DEFINITION,
                            std::cmp::Reverse(inst.id),
                        ) > (
                            best.instance_type == INSTANCE_TYPE_DEFINITION,
                            std::cmp::Reverse(best.id),
                        );
                        if better {
                            slot.insert((sym.clone(), inst.clone()));
                        }
                    }
                }
            }

            let parents: Vec<_> = parents
                .into_iter()
                .filter_map(|(symbol_ref, from_instance)| {
                    let (to_symbol, to_instance) = target.get(&symbol_ref.to_symbol)?;
                    Some(ParentReference {
                        symbol_ref,
                        to_symbol: to_symbol.clone(),
                        to_instance: to_instance.clone(),
                        from_instance,
                    })
                })
                .collect();

            let nodes: Vec<_> = current
                .into_iter()
                .map(|(sym, instance, object, project)| SelectionNode {
                    symbol: sym,
                    symbol_instance: instance,
                    object,
                    project,
                    query_statements: vec![],
                })
                .collect();

            // A reference whose symbol has no instance to end on (none
            // visible, or none the neighbour holds) is not in the family, as
            // it was not when the read joined the instances itself.
            let mut children: Vec<_> = children
                .into_iter()
                .filter_map(
                    |(parent_symbol, sym, from_instance, sym_ref, from_object)| {
                        let symbol_instance = child_targets.get(&sym.id)?.clone();
                        Some(ChildReference {
                            parent_symbol,
                            symbol: sym,
                            symbol_instance,
                            from_instance,
                            symbol_ref: sym_ref,
                            from_object,
                        })
                    },
                )
                .collect();

            children.sort_by_key(|child| (child.from_instance.id, child.symbol_instance.id));

            let has_parents: Vec<_> = has_parents
                .into_iter()
                .map(
                    |(child_symbol, child_instance, parent_symbol, parent_instance)| {
                        HasParentReference {
                            child_symbol,
                            child_instance,
                            parent_symbol,
                            parent_instance,
                        }
                    },
                )
                .collect();

            let mut has_children: Vec<_> = has_children
                .into_iter()
                .map(
                    |(
                        parent_symbol,
                        parent_instance,
                        child_symbol,
                        child_instance,
                        parent_object,
                    )| {
                        HasChildReference {
                            parent_symbol,
                            parent_instance,
                            child_symbol,
                            child_instance,
                            parent_object,
                        }
                    },
                )
                .collect();

            has_children.sort_by_key(|child| (child.parent_instance.id, child.child_instance.id));

            Ok(Selection {
                nodes,
                parents,
                children,
                has_parents,
                has_children,
                budget_bounded,
                capped,
                families,
            })
        };

        // Checked::new runs has_eph_leak; bails with a uniform error on leak.
        super::selection::Checked::new(selection?, eph)
    }

    /// The instance a reference to each of `symbols` ends on: one per symbol.
    ///
    /// A reference names a symbol, and a symbol declared in five headers has
    /// five instances, so which of them an edge is drawn to is a choice.  It
    /// is made the way the parents side makes it in [`Self::find_symbol`]:
    /// the definition if there is one, then the lowest id, so the same query
    /// draws the same edge twice running.  `within` narrows the choice to the
    /// instances a neighbour statement holds, which are the ones that can be
    /// in the answer.
    ///
    /// One row per symbol comes back, however many instances it has.
    async fn reference_targets(
        &self,
        symbols: Vec<i64>,
        within: Option<&InstanceSet>,
        eph: &EphContext,
    ) -> Result<HashMap<i64, SymbolInstance>> {
        use crate::schema_diesel::symbol_instances;

        let _span = tracing::info_span!("reference_targets", symbols = symbols.len()).entered();
        let t0 = std::time::Instant::now();

        // One query for every visible layer: the choice is per symbol, and a
        // persistent and an ephemeral branch would each make their own.
        let vis = EphVisibility::combined(eph);
        let mut query = symbol_instances::table
            .filter(symbol_instances::symbol.eq_any(symbols))
            .filter(vis.pred("symbol_instances.layer"))
            .distinct_on(symbol_instances::symbol)
            .order((
                symbol_instances::symbol,
                symbol_instances::instance_type
                    .eq(INSTANCE_TYPE_DEFINITION)
                    .desc(),
                symbol_instances::id,
            ))
            .select(SymbolInstance::as_select())
            .into_boxed::<Pg>();
        if let Some(within) = within {
            query = query.filter(within.holds("symbol_instances.id"));
        }
        let rows: std::sync::Arc<Vec<SymbolInstance>> = self
            .cached_load(query)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to load reference targets: {}", e))?;
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            result_rows = rows.len(),
            "reference_targets completed",
        );
        Ok(rows
            .iter()
            .map(|instance| (instance.symbol, instance.clone()))
            .collect())
    }
}
