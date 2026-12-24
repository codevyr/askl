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
        /// Canonical, as [`ScopeContext::of_ids`] builds it: each scope
        /// builder says, per neighbour, whether it binds a whole set or a
        /// cut one (`legacy_cut_ids`).
        ids: Vec<SymbolInstanceId>,
        filter: Option<NodePredicate>,
        /// Every neighbour statement on this side is in the scope, by its
        /// rows (`ids`) or by its predicate (`filter`).  A family read to its
        /// end against such a scope is then silent about a row only if the
        /// row relates to none of them.  False when some neighbour is left
        /// out (a bare child that will be derived later, or a cut
        /// neighbour's rows): the family then speaks
        /// only for the rows in `ids`.
        whole_side: bool,
    },
    /// No neighbour statement on this side at all, so nothing can consume
    /// this neighbourhood, not even the display path.  Also a side whose
    /// neighbours are all optional statements read after this one, each of
    /// which reads the edge itself (`askld`'s `scope_helpers::read_later`).
    Absent,
    /// A neighbour statement exists but will compute the relationship from
    /// ITS side, so this side defers.  The deferral is provably one-sided: a conditioned
    /// child puts its parent's children-scope in `Scope`, never here.
    Deferred,
    /// Run the query without any scope constraint.
    Unscoped,
}

impl ScopeContext {
    /// A scope of its neighbours' rows `ids` (and `filter`): THE ONE
    /// BUILDER OF A SCOPE OF IDS.  The ids are a set, bound in every family
    /// read of the side (`= ANY($n)`), so they are put in canonical order
    /// here ([`canonical_ids`]), as every other bound id list is: a
    /// neighbour's rows come in the order an unordered read returned them,
    /// and the binds of the same query must not differ from run to run.
    pub fn of_ids(
        ids: impl IntoIterator<Item = SymbolInstanceId>,
        filter: Option<NodePredicate>,
        whole_side: bool,
    ) -> Self {
        ScopeContext::Scope {
            ids: canonical_ids(ids),
            filter,
            whole_side,
        }
    }

    /// True for a composition-driven scope (`A { B }`), where the query's rows
    /// feed a Rust-side intersection and so must NOT be budget-bounded.
    /// `Absent`, `Deferred` and `Unscoped` are display-only neighbourhoods,
    /// safe to bound.
    pub fn is_scope(&self) -> bool {
        matches!(self, ScopeContext::Scope { .. })
    }
}

/// Which neighbourhood families one side of a statement can actually feed.
///
/// A side reads the REFS families only when the relationship carries REFS
/// and the containment families only when it carries HAS.  So `mod("x") {
/// has func }` never looks at a REFS family, which cost 10.9 s on the real
/// index.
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
    Children(Vec<SymbolInstanceId>),
    /// Resolved instances must be parents of these child IDs.
    Parents(Vec<SymbolInstanceId>),
}

/// Resolve a node predicate to instance IDs by running a CurrentQuery.
///
/// Runs in Combined (legacy-visibility) mode through the SQL cache: the
/// ScopeRole reference-subqueries below consult chain-visible rows, so the
/// persistent/eph partition union would not equal the legacy result.  The
/// query is still cached — chain binds are part of the key.
impl Index {
    async fn resolve_filter_to_ids(
        &self,
        filter: &NodePredicate,
        role: Option<&ScopeRole>,
        eph: &EphContext,
    ) -> Result<Operand<SymbolInstanceId>> {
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

        let limit = ReadLimit::of(eph);
        let query = query.limit(limit.get());
        let results: std::sync::Arc<Vec<(Symbol, SymbolInstance, Object, Project)>> = self
            .cached_load_limited(limit, query)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to resolve filter to IDs: {}", e))?;
        // A scope that filled its limit is not all of the neighbour: whatever
        // is read against it cannot prove a row unrelated.  Say so.
        let cut = limit.is_cut(results.len());
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            result_rows = results.len(),
            result_bytes = super::sql_cache::vec_weight(results.as_ref()),
            "resolve_filter_to_ids completed",
        );
        Ok(Operand::canonical(
            results.iter().map(|(_, inst, _, _)| inst.instance_id()),
            cut,
        ))
    }

    /// Resolve a Scope's fields into a set of instance IDs for filtering:
    /// cut when the resolution of its predicate was cut by the read limit.
    async fn resolve_scope_ids(
        &self,
        ids: &[SymbolInstanceId],
        filter: &Option<NodePredicate>,
        role: Option<&ScopeRole>,
        eph: &EphContext,
    ) -> Result<Operand<SymbolInstanceId>> {
        let mut all_ids = ids.to_vec();
        let mut cut = false;
        if let Some(ref f) = filter {
            let resolved = self.resolve_filter_to_ids(f, role, eph).await?;
            cut = resolved.is_cut();
            all_ids.extend(resolved.iter());
        }
        Ok(Operand::canonical(all_ids, cut))
    }
}

/// A row of the statement's own read: what becomes its answer.
type CurrentRow = (Symbol, SymbolInstance, Object, Project);
/// A reference to one of `current`'s symbols, and the instance it is in.
type ParentRow = (SymbolRef, SymbolInstance);
/// One row per reference out of `current` (see `ChildSelectionTuple`).
type ChildRow = (Symbol, Symbol, SymbolInstance, SymbolRef, Object);
/// A container of one of `current`'s instances.
type HasParentRow = (Symbol, SymbolInstance, Symbol, SymbolInstance);
/// An instance contained in one of `current`'s instances.
type HasChildRow = (Symbol, SymbolInstance, Symbol, SymbolInstance, Object);

/// What every read of one [`Index::find_symbol`] shares.
struct StatementReads<'a> {
    index: &'a Index,
    filter: &'a NodePredicate,
    /// The limit the neighbour families are read with: the caller's
    /// [`ReadBound::limit`].
    limit: ReadLimit,
    /// How the statement's own rows are bounded: the caller's
    /// [`ReadBound::own`] (kept to the read cap, unit U2b; by id, unit U2).
    own: OwnRows,
    eph: &'a EphContext,
    /// How many layers are visible, for the spans.
    eph_count: usize,
}

/// The neighbour families of one statement, as read.
struct FamilyRows {
    parents: Vec<ParentRow>,
    /// What the parents family was read against, and whether that scope was
    /// itself cut; `None` for a family nobody read.
    parents_within: Option<(Within, bool)>,
    children: ChildrenRows,
    has_parents: Vec<HasParentRow>,
    has_children: Vec<HasChildRow>,
}

/// The children family of one statement, as read.
struct ChildrenRows {
    rows: Vec<ChildRow>,
    /// The neighbour the family is read against: `None` when no one reads
    /// the family, `Some(None)` for every neighbour there is,
    /// `Some(Some(_))` for the instances a neighbour statement holds.
    within: Option<Option<InstanceSet>>,
    /// Whether the family's scope was itself cut.
    scope_cut: bool,
    /// The instance each of the references ends on.
    targets: HashMap<SymbolId, SymbolInstance>,
}

/// The ids of an ids-only neighbour scope (the probe-resolved /
/// computed-selection case), which is what scopes the containment families.
/// This is what keeps a broad container's has-family from materialising its
/// entire containment neighbourhood (measured 214k rows / 142MB) when the
/// neighbour is already known to a small id set.  Predicate scopes and
/// `Deferred`/`Unscoped` keep the unconstrained behaviour: the refs-deferral
/// contract does not extend to containment, because the deferring side
/// cannot know the neighbour will produce the same containment rows.
fn ids_only_scope(scope: &ScopeContext) -> Option<&[SymbolInstanceId]> {
    match scope {
        ScopeContext::Scope {
            ids, filter: None, ..
        } => Some(ids),
        _ => None,
    }
}

/// Whether a scope holds every neighbour statement on its side.
fn is_whole_side(scope: &ScopeContext) -> bool {
    matches!(
        scope,
        ScopeContext::Scope {
            whole_side: true,
            ..
        }
    )
}

/// Whether a containment family is read on a side.
///
/// The graph's containment comes from asking about the answer's own nodes
/// (`find_has_edges_between`), so a side with NO neighbour statement has
/// no reader of its containment family at all, and the query is not worth
/// issuing: bare `mod("amdgpu")` spent 2.5 s fetching 178,807 rows for a
/// family nobody looked at.
///
/// `Deferred` is deliberately NOT included.  It means a neighbour
/// exists and will compute the relationship from its side, but the
/// deferring side cannot know the neighbour produces the same CONTAINMENT
/// rows, so containment still materialises there.
fn reads_containment(demanded: bool, scope: &ScopeContext) -> bool {
    demanded && !matches!(scope, ScopeContext::Absent)
}

/// Keep only the containment rows whose contained instance is in `scope`.
fn contained_in(
    q: super::mixins::HasChildrenQuery<'static>,
    scope: Option<&[SymbolInstanceId]>,
) -> super::mixins::HasChildrenQuery<'static> {
    use crate::schema_diesel::symbol_instances;
    let contained_instance = super::mixins::CONTAINED_INSTANCE_ALIAS;
    match scope {
        Some(scope_ids) => q.filter(
            contained_instance
                .field(symbol_instances::dsl::id)
                .eq_any(scope_ids.to_vec()),
        ),
        None => q,
    }
}

impl StatementReads<'_> {
    /// The statement's own rows, and what their read found.
    ///
    /// KEPT TO THE READ CAP AS ANY READ OF A STATEMENT'S ROWS (unit U2b,
    /// [`SymbolCap`]): first the symbols, at most `cap + 1`, counted over
    /// every row the statement's words select ([`Index::kept_symbols`]);
    /// then the rows of those symbols that pass the words, by the symbols'
    /// ids, at most the row budget.  Cut past the cap in symbols; shown in
    /// part past the row budget with every symbol found.  Read by id (unit
    /// U2), the rows are bounded by the ids and never cut.  With the cap
    /// disabled, the rows alone, unbounded.
    async fn select_current(&self) -> Result<(Vec<CurrentRow>, CapOutcome)> {
        let _select_current: tracing::span::EnteredSpan =
            tracing::info_span!("select_current", eph_count = self.eph_count).entered();
        let t0 = std::time::Instant::now();

        let (predicate, limit, symbols_cut) = match self.own {
            OwnRows::ById(limit) => (self.filter.clone(), limit, None),
            OwnRows::Kept { cap, cut } => (self.filter.clone(), cap.rows(), Some(cut)),
            OwnRows::Capped(cap) if cap.symbols() == ReadLimit::UNLIMITED => {
                (self.filter.clone(), ReadLimit::UNLIMITED, None)
            }
            OwnRows::Capped(cap) => {
                let kept = self.index.kept_symbols(self.filter, cap, self.eph).await?;
                if kept.ids.is_empty() {
                    return Ok((Vec::new(), CapOutcome::Whole));
                }
                let mut parts = vec![
                    self.filter.filter().clone(),
                    crate::db_diesel::CompositeFilter::leaf(
                        crate::db_diesel::LabelRowsMixin::of_symbols(&kept.ids),
                    ),
                ];
                // Not every instance read (unit D2): the rows the symbols were counted
                // over, a row of each, are the rows kept.
                if let Some(rows) = &kept.rows {
                    parts.push(crate::db_diesel::CompositeFilter::leaf(
                        crate::db_diesel::SymbolInstanceIdMixin::new(rows.ids()),
                    ));
                }
                (NodePredicate::and(parts), cap.rows(), Some(kept.cut))
            }
        };
        // Driven by the index, testing nothing: the statement's rows.
        let drive = Drive::own_read(predicate, limit);
        let rows: Vec<CurrentRow> = self
            .index
            .cached_load_partitioned(self.eph, Some(limit), |vis| drive.render(vis))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to load symbols: {}", e))?;
        let outcome = match symbols_cut {
            Some(true) => CapOutcome::Cut,
            Some(false) if limit.is_cut(rows.len()) => CapOutcome::InPart,
            _ => CapOutcome::Whole,
        };
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            result_rows = rows.len(),
            result_bytes = super::sql_cache::vec_weight(&rows),
            ?outcome,
            "select_current completed",
        );
        Ok((rows, outcome))
    }

    /// The parents family, read when its side demands references and has a
    /// neighbour that does not defer; with what it was read against.
    async fn parents_family(
        &self,
        current_ids: &[SymbolInstanceId],
        current_symbols: &SymbolsOf,
        demand: Option<RefTest>,
        scope: &ScopeContext,
    ) -> Result<(Vec<ParentRow>, Option<(Within, bool)>)> {
        let test = match (demand, scope) {
            (None, _) => return Ok((vec![], None)),
            (_, ScopeContext::Absent | ScopeContext::Deferred) => return Ok((vec![], None)),
            (Some(test), _) => test,
        };
        let _parents_span: tracing::span::EnteredSpan = tracing::info_span!(
            "select_parents",
            scope = if scope.is_scope() {
                "scoped"
            } else {
                "unscoped"
            },
            source_count = current_ids.len(),
            eph_count = self.eph_count,
        )
        .entered();
        let t0 = std::time::Instant::now();

        let (rows, within) = match scope {
            ScopeContext::Scope {
                ids,
                filter: scope_filter,
                whole_side,
            } => {
                let role = ScopeRole::Parents(current_ids.to_vec());
                let scope = self
                    .index
                    .resolve_scope_ids(ids, scope_filter, Some(&role), self.eph)
                    .await?;
                // A scope whose predicate filled the read limit is some of
                // the neighbour.  It is bound all the same; the family read
                // against it is recorded cut (`family_reads`).
                let scope_ids: &[SymbolInstanceId] = match &scope {
                    Operand::Whole(set) => set.ids(),
                    Operand::Cut(set) => set.legacy_cut_ids(),
                };
                let within = (
                    if *whole_side {
                        Within::Everything
                    } else {
                        Within::Ids(scope_ids.to_vec())
                    },
                    scope.is_cut(),
                );
                // Always apply scope filter. When scope_ids is empty,
                // eq_any([]) correctly returns zero rows (scope
                // specified but matched nothing).
                let rows = self
                    .select_parents(current_symbols, test, Some(scope_ids))
                    .await?;
                (rows, within)
            }
            _ => (
                self.select_parents(current_symbols, test, None).await?,
                (Within::Everything, false),
            ),
        };
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            result_rows = rows.len(),
            result_bytes = super::sql_cache::vec_weight(&rows),
            "select_parents completed",
        );
        Ok((rows, Some(within)))
    }

    /// The references to `current`'s symbols that pass `test`, from the
    /// instances in `scope` when there is one.  The symbols are bound as
    /// values, from the rows `current` holds (see `targets_symbols_of`).
    async fn select_parents(
        &self,
        current_symbols: &SymbolsOf,
        test: RefTest,
        scope: Option<&[SymbolInstanceId]>,
    ) -> Result<Vec<ParentRow>> {
        use crate::schema_diesel::symbol_instances;
        self.index
            .cached_load_partitioned(self.eph, Some(self.limit), |vis| {
                let mut q = build_parents_query(current_symbols.into(), test, vis);
                if let Some(scope_ids) = scope {
                    let parent_decls = PARENT_DECLS_ALIAS;
                    q = q.filter(
                        parent_decls
                            .field(symbol_instances::dsl::id)
                            .eq_any(scope_ids.to_vec()),
                    );
                }
                q.limit(self.limit.get())
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to load symbol references: {}", e))
    }

    /// The children family, read when its side demands references and has a
    /// neighbour that does not defer: its scope resolved, the references,
    /// then the instance each of them ends on.
    async fn children_family(
        &self,
        current_ids: &[SymbolInstanceId],
        demand: Option<RefTest>,
        scope: &ScopeContext,
        listing: Option<&Traversal>,
    ) -> Result<ChildrenRows> {
        let (within, scope_cut) = self.children_within(current_ids, demand, scope).await?;
        let rows = match (&within, demand) {
            (None, _) | (_, None) => vec![],
            (Some(within), Some(test)) => {
                self.select_children(current_ids, test, within.as_ref(), listing)
                    .await?
            }
        };

        // The instance each of those references ends on.
        let targets: HashMap<SymbolId, SymbolInstance> = match &within {
            Some(within) if !rows.is_empty() => {
                let referred = canonical_ids(rows.iter().map(|(_, sym, ..)| sym.symbol_id()));
                self.index
                    .reference_targets(referred, within.as_ref(), self.eph)
                    .await?
            }
            _ => HashMap::new(),
        };
        Ok(ChildrenRows {
            rows,
            within,
            scope_cut,
            targets,
        })
    }

    /// The neighbour the children family is read against, resolved, and
    /// whether that resolution was cut; see [`ChildrenRows::within`].
    async fn children_within(
        &self,
        current_ids: &[SymbolInstanceId],
        demand: Option<RefTest>,
        scope: &ScopeContext,
    ) -> Result<(Option<Option<InstanceSet>>, bool)> {
        Ok(match scope {
            _ if demand.is_none() => (None, false),
            ScopeContext::Absent | ScopeContext::Deferred => (None, false),
            ScopeContext::Unscoped => (Some(None), false),
            ScopeContext::Scope {
                ids,
                filter: scope_filter,
                ..
            } => {
                let role = ScopeRole::Children(current_ids.to_vec());
                let scope = self
                    .index
                    .resolve_scope_ids(ids, scope_filter, Some(&role), self.eph)
                    .await?;
                // As on the parents side: a cut scope is bound, and the
                // family read against it is recorded cut.
                let scope_cut = scope.is_cut();
                let scope_ids = match scope {
                    Operand::Whole(set) => set.into_ids(),
                    Operand::Cut(set) => set.legacy_cut_ids().to_vec(),
                };
                (Some(Some(InstanceSet::Ids(scope_ids))), scope_cut)
            }
        })
    }

    /// The references out of `current` that pass `test`, ending in `within`
    /// when it is a neighbour's instances; one row per reference, so the
    /// limit counts what `current` refers to and not how many instances the
    /// symbols referred to happen to have.
    async fn select_children(
        &self,
        current_ids: &[SymbolInstanceId],
        test: RefTest,
        within: Option<&InstanceSet>,
        listing: Option<&Traversal>,
    ) -> Result<Vec<ChildRow>> {
        let _select_children: tracing::span::EnteredSpan = tracing::info_span!(
            "select_children",
            scope = if within.is_some() {
                "scoped"
            } else {
                "unscoped"
            },
            source_count = current_ids.len(),
            eph_count = self.eph_count,
        )
        .entered();
        let t0 = std::time::Instant::now();
        let sources = InstanceSet::Ids(current_ids.to_vec());
        let rows = self
            .index
            .cached_load_partitioned(self.eph, Some(self.limit), |vis| {
                let mut q = build_children_query(&sources, test, vis);
                if let Some(expr) = listing.and_then(|l| l.compose_children(vis)) {
                    q = q.filter(expr);
                }
                // A scope is always applied: an empty one
                // correctly returns zero rows (specified, and it
                // matched nothing).
                if let Some(scope) = within {
                    q = q.filter(children_in_scope(scope, vis));
                }
                q.limit(self.limit.get())
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to load symbol references: {}", e))?;
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            result_rows = rows.len(),
            result_bytes = super::sql_cache::vec_weight(&rows),
            "select_children completed",
        );
        Ok(rows)
    }

    /// The containers of `current`'s instances, among the instances in
    /// `scope` when there is one.
    async fn select_has_parents(
        &self,
        current_ids: &[SymbolInstanceId],
        scope: Option<&[SymbolInstanceId]>,
    ) -> Result<Vec<HasParentRow>> {
        use crate::schema_diesel::symbol_instances;
        let _has_parents_span: tracing::span::EnteredSpan = tracing::info_span!(
            "select_has_parents",
            source_count = current_ids.len(),
            eph_count = self.eph_count,
        )
        .entered();
        let t0 = std::time::Instant::now();

        let rows: Vec<HasParentRow> = self
            .index
            .cached_load_partitioned(self.eph, Some(self.limit), |vis| {
                let mut q = containers_of(current_ids.to_vec(), self.limit, vis);
                if let Some(scope_ids) = scope {
                    q = q.filter(
                        CONTAINER_INSTANCE_ALIAS
                            .field(symbol_instances::dsl::id)
                            .eq_any(scope_ids.to_vec()),
                    );
                }
                q
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to load containment parents: {}", e))?;
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            result_rows = rows.len(),
            result_bytes = super::sql_cache::vec_weight(&rows),
            "select_has_parents completed",
        );
        Ok(rows)
    }

    /// The instances contained in `current`'s instances, among the instances
    /// in `scope` when there is one: filtered when the listing constrains
    /// them, through the candidates otherwise.
    async fn select_has_children(
        &self,
        current_ids: &[SymbolInstanceId],
        scope: Option<&[SymbolInstanceId]>,
        listing: Option<&Traversal>,
    ) -> Result<Vec<HasChildRow>> {
        let source_count = current_ids.len();
        let _has_children_span: tracing::span::EnteredSpan = tracing::info_span!(
            "select_has_children",
            source_count = source_count,
            eph_count = self.eph_count,
        )
        .entered();
        let t0 = std::time::Instant::now();

        let rows = if listing.is_some_and(Traversal::constrains_has_children) {
            self.has_children_filtered(current_ids, scope, listing)
                .await?
        } else {
            self.has_children_via_candidates(current_ids, scope).await?
        };
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            result_rows = rows.len(),
            result_bytes = super::sql_cache::vec_weight(&rows),
            "select_has_children completed",
        );
        Ok(rows)
    }

    /// The contained instances under the listing.
    async fn has_children_filtered(
        &self,
        current_ids: &[SymbolInstanceId],
        scope: Option<&[SymbolInstanceId]>,
        listing: Option<&Traversal>,
    ) -> Result<Vec<HasChildRow>> {
        self.index
            .cached_load_partitioned(self.eph, Some(self.limit), |vis| {
                let mut q = build_has_children_query(&InstanceSet::Ids(current_ids.to_vec()), vis);
                if let Some(expr) = listing.and_then(|l| l.compose_has_children(vis)) {
                    q = q.filter(expr);
                }
                contained_in(q, scope).limit(self.limit.get())
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to load containment children: {}", e))
    }

    /// Fast path: CTE-materialised source set (planner-hint fix).
    async fn has_children_via_candidates(
        &self,
        current_ids: &[SymbolInstanceId],
        scope: Option<&[SymbolInstanceId]>,
    ) -> Result<Vec<HasChildRow>> {
        self.index
            .cached_load_partitioned(self.eph, Some(self.limit), |vis| {
                let candidates = has_children_candidates(current_ids.to_vec(), vis);
                let children =
                    build_has_children_query(&InstanceSet::Of(candidates.name().clone()), vis);
                With::new(
                    vec![candidates],
                    contained_in(children, scope).limit(self.limit.get()),
                )
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to load containment children: {}", e))
    }
}

/// How far each family was read, from what it was read against and how
/// many rows it returned under `limit`.
fn family_reads(
    rows: &FamilyRows,
    parent_scope: &ScopeContext,
    children_scope: &ScopeContext,
    demands: FamilyDemands,
    limit: ReadLimit,
) -> FamilyReads {
    let sorted = |ids: Vec<SymbolInstanceId>| canonical_ids(ids);
    let read_of = |rows: usize, within: Option<(Within, bool)>| match within {
        None => FamilyRead::Unread,
        Some((_, true)) => FamilyRead::Cut,
        Some((within, false)) => FamilyRead::of_read(rows, limit, within),
    };
    let has_within = |read: bool, scope_ids: Option<&[SymbolInstanceId]>, whole_side: bool| {
        read.then(|| match scope_ids {
            Some(ids) if !whole_side => (Within::Ids(sorted(ids.to_vec())), false),
            _ => (Within::Everything, false),
        })
    };
    // A reference family is whole for the test it was read under and no
    // other; one nobody read has no test and says nothing.
    let read_under = |read: FamilyRead, test: Option<RefTest>| match test {
        Some(test) => ReferenceRead::under(read, test),
        None => read.into(),
    };
    let children_whole_side = is_whole_side(children_scope);
    FamilyReads {
        parents: read_under(
            read_of(
                rows.parents.len(),
                rows.parents_within
                    .clone()
                    .map(|(within, cut)| match within {
                        Within::Ids(ids) => (Within::Ids(sorted(ids)), cut),
                        everything => (everything, cut),
                    }),
            ),
            demands.parent.refs,
        ),
        children: read_under(
            read_of(
                rows.children.rows.len(),
                rows.children.within.as_ref().map(|within| match within {
                    Some(InstanceSet::Ids(ids)) if !children_whole_side => {
                        (Within::Ids(sorted(ids.clone())), rows.children.scope_cut)
                    }
                    _ => (Within::Everything, rows.children.scope_cut),
                }),
            ),
            demands.children.refs,
        ),
        has_parents: read_of(
            rows.has_parents.len(),
            has_within(
                reads_containment(demands.parent.has, parent_scope),
                ids_only_scope(parent_scope),
                is_whole_side(parent_scope),
            ),
        ),
        has_children: read_of(
            rows.has_children.len(),
            has_within(
                reads_containment(demands.children.has, children_scope),
                ids_only_scope(children_scope),
                children_whole_side,
            ),
        ),
    }
}

/// The instance a reference to each of `current`'s symbols ends on.
///
/// The parents query is filtered by `to_symbol ∈ symbols(source_ids)`,
/// and `source_ids` are `current`'s instances, so every referenced
/// symbol is one we already hold — no query, no fan-out.
///
/// Which instance a reference terminates on is a genuine choice
/// (a symbol declared in five headers has five), and every
/// candidate is in the result by construction.  Prefer the
/// definition, then the lowest id, so the same query draws the
/// same edge twice running; the old join left it to whichever row
/// the planner happened to return first.
fn targets_in_current(current: &[CurrentRow]) -> HashMap<SymbolId, (Symbol, SymbolInstance)> {
    let mut target: HashMap<SymbolId, (Symbol, SymbolInstance)> = HashMap::new();
    for (sym, inst, _, _) in current {
        match target.entry(sym.symbol_id()) {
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
    target
}

/// The containment rows as references, the contained ones in a stable
/// order.
fn containment_references(
    has_parents: Vec<HasParentRow>,
    has_children: Vec<HasChildRow>,
) -> (Vec<HasParentReference>, Vec<HasChildReference>) {
    let has_parents: Vec<_> = has_parents
        .into_iter()
        .map(
            |(child_symbol, child_instance, parent_symbol, parent_instance)| HasParentReference {
                child_symbol,
                child_instance,
                parent_symbol,
                parent_instance,
            },
        )
        .collect();

    let mut has_children: Vec<_> = has_children
        .into_iter()
        .map(
            |(parent_symbol, parent_instance, child_symbol, child_instance, parent_object)| {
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
    (has_parents, has_children)
}

/// The selection: `current` as its nodes, and the families as the
/// references between them and their neighbours.
fn assemble_selection(
    current: Vec<CurrentRow>,
    rows: FamilyRows,
    outcome: CapOutcome,
    families: FamilyReads,
) -> Selection {
    let _collect_span: tracing::span::EnteredSpan = tracing::debug_span!("collect").entered();

    // Rebuild the target side of each reference from `current`.
    let target = targets_in_current(&current);
    let parents: Vec<_> = rows
        .parents
        .into_iter()
        .filter_map(|(symbol_ref, from_instance)| {
            let (to_symbol, to_instance) = target.get(&symbol_ref.target())?;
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
    let child_targets = rows.children.targets;
    let mut children: Vec<_> = rows
        .children
        .rows
        .into_iter()
        .filter_map(
            |(parent_symbol, sym, from_instance, sym_ref, from_object)| {
                let symbol_instance = child_targets.get(&sym.symbol_id())?.clone();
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

    let (has_parents, has_children) = containment_references(rows.has_parents, rows.has_children);

    let mut selection = Selection::new();
    selection.nodes = nodes;
    selection.parents = parents;
    selection.children = children;
    selection.has_parents = has_parents;
    selection.has_children = has_children;
    selection.families = families;
    match outcome {
        CapOutcome::Whole => {}
        CapOutcome::InPart => selection.mark_not_every_instance_read(),
        CapOutcome::Cut => selection.mark_cut(),
    }
    selection
}

impl Index {
    /// A statement's own read: its rows (`current`) and the neighbour
    /// families its sides demand, under the bound its caller decided.
    ///
    /// The reads are issued one after another, in this order: `current`;
    /// the parents (after resolving their scope); the children's scope, the
    /// children and the instances they end on; the containers; the
    /// contained.  Each family is read against `current`'s instances, so
    /// none can start before `current` has returned.
    pub async fn find_symbol(
        &self,
        filter: &NodePredicate,
        parent_scope: ScopeContext,
        children_scope: ScopeContext,
        demands: FamilyDemands,
        bound: ReadBound,
        eph: &EphContext,
    ) -> Result<super::selection::Checked<Selection>> {
        let reads = StatementReads {
            index: self,
            filter,
            limit: bound.limit(),
            own: bound.own(),
            eph,
            eph_count: eph.visible_ids().len(),
        };

        let (current, outcome) = reads.select_current().await?;

        // Use the IDs that survived current's filters (type, name, etc.)
        // so that parents/children queries don't process instances that
        // current excluded.  Sorted: SQL result order is plan-dependent and
        // these ids become rendered binds in downstream cache keys.  They
        // are the statement's own rows, cut or not: each family is read for
        // the rows the selection holds, which is what it is used for.
        let current_ids = canonical_ids(current.iter().map(|(_, inst, _, _)| inst.instance_id()));
        // Their symbols, by the layer of each instance: what the parents
        // family looks for, bound as values (a read names the symbols it
        // looks for), sorted and each once for the same reason.
        let current_symbols = SymbolsOf::of(current.iter().map(|(_, inst, _, _)| inst));

        let (parents, parents_within) = reads
            .parents_family(
                &current_ids,
                &current_symbols,
                demands.parent.refs,
                &parent_scope,
            )
            .await?;

        // What the readers of the children families list; see `FamilyDemand`.
        let children_listing: Option<Traversal> = demands
            .children
            .listing
            .map(|mode| Traversal::default().direct_only(mode));

        let children = reads
            .children_family(
                &current_ids,
                demands.children.refs,
                &children_scope,
                children_listing.as_ref(),
            )
            .await?;

        let has_parents = if reads_containment(demands.parent.has, &parent_scope) {
            reads
                .select_has_parents(&current_ids, ids_only_scope(&parent_scope))
                .await?
        } else {
            vec![]
        };
        let has_children = if reads_containment(demands.children.has, &children_scope) {
            reads
                .select_has_children(
                    &current_ids,
                    ids_only_scope(&children_scope),
                    children_listing.as_ref(),
                )
                .await?
        } else {
            vec![]
        };

        // `current` is what becomes the answer, so a `current` its read cut
        // (more symbols than the cap, or rows past the row budget, unit
        // U2b) is flagged and the owning command warns, saying which.
        //
        // A LIMIT THAT CUT A READ DISQUALIFIES THAT READ AND NOTHING ELSE.
        //
        // The flag says this statement's OWN rows were cut, and nothing more:
        // the selection is then a subset of what the statement means, so it
        // must not narrow a neighbour.
        //
        // The neighbourhood families are deliberately NOT consulted, though
        // they carry a LIMIT.  A family that filled its limit is evidence that
        // stops short.  It can still keep a row (a row it holds is a true
        // row), but it can no longer prove one unrelated, and that is all it
        // loses: the family is recorded `Cut` and the statement stays whole.
        // It used to make the statement capped, which reported a fully read
        // name as "too many results" and left it un-narrowed (`"i915_ggtt"`
        // returns one symbol while its parents family runs to 2540 rows).
        let rows = FamilyRows {
            parents,
            parents_within,
            children,
            has_parents,
            has_children,
        };
        let families = family_reads(&rows, &parent_scope, &children_scope, demands, reads.limit);
        let selection = assemble_selection(current, rows, outcome, families);

        // Checked::new runs has_eph_leak; bails with a uniform error on leak.
        super::selection::Checked::new(selection, eph)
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
        symbols: Vec<SymbolId>,
        within: Option<&InstanceSet>,
        eph: &EphContext,
    ) -> Result<HashMap<SymbolId, SymbolInstance>> {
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
            .map(|instance| (instance.symbol_id(), instance.clone()))
            .collect())
    }
}
