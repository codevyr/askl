use anyhow::Result;
use diesel::connection::SimpleConnection;
use diesel::pg::{Pg, PgConnection};
use diesel::prelude::*;
use diesel_async::pooled_connection::bb8;
use diesel_async::pooled_connection::{
    AsyncDieselConnectionManager, ManagerConfig, RecyclingMethod,
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use diesel_migrations::MigrationHarness;

use crate::models_diesel::{ContentRow, Object, Project, Symbol, SymbolInstance, SymbolRef};
use crate::symbols::FileId;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

/// Boxed future used by [`Index::with_eph_layer`]'s callback so the closure
/// can borrow from the `EphTransaction` across `await` points.
pub type EphScopedFut<'b, R> = Pin<Box<dyn Future<Output = Result<R>> + 'b>>;

use super::cte::{
    build_has_children_query, find_edges_relations, has_children_candidates, EdgesBetween,
};
use super::mixins::{
    ChildrenQuery, CompositeFilter, CurrentIdQuery, CurrentQuery, DirectOnlyMixin, EphVisibility,
    HasParentsQuery, ParentsQuery, TraversalMode, CONTAINER_INSTANCE_ALIAS, CONTAINER_SYMBOL_ALIAS,
    CONTAINER_TYPE_ALIAS, INSTANCE_TYPE_DEFINITION, PARENT_DECLS_ALIAS, PARENT_SYMBOLS_ALIAS,
};
use super::selection::{
    is_eph_leak, ChildReference, EphContext, FamilyRead, FamilyReads, HasChildReference,
    HasParentReference, ParentReference, ReferenceRead, RootLayer, Selection, SelectionNode,
    Within,
};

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

/// Build a base CurrentQuery (symbols ⋈ instances ⋈ projects ⋈ objects).
/// Applies ephemeral visibility filter: only rows in the visible layer set
/// and rows belonging to the given ephemeral layers are returned.
fn build_current_query(vis: &EphVisibility) -> CurrentQuery<'static> {
    use crate::schema_diesel::*;
    let mut query = symbols::dsl::symbols
        .inner_join(
            symbol_instances::dsl::symbol_instances
                .on(symbols::dsl::id.eq(symbol_instances::dsl::symbol)),
        )
        .inner_join(projects::dsl::projects.on(symbols::dsl::project_id.eq(projects::dsl::id)))
        .inner_join(objects::dsl::objects.on(objects::dsl::id.eq(symbol_instances::dsl::object_id)))
        .select((
            Symbol::as_select(),
            SymbolInstance::as_select(),
            Object::as_select(),
            Project::as_select(),
        ))
        .into_boxed::<Pg>();

    // Ephemeral visibility on the selected-row columns, rendered by the
    // partition token (records the columns for the eph-branch guard).
    query = query.filter(vis.pred("symbols.layer"));
    query = query.filter(vis.pred("symbol_instances.layer"));

    query
}

/// [`build_current_query`]'s join tree projected to `symbol_instances.id`
/// — the probe shape (see [`Index::probe_instance_ids`]).
fn build_current_id_query(vis: &EphVisibility) -> CurrentIdQuery<'static> {
    use crate::schema_diesel::*;
    let mut query = symbols::dsl::symbols
        .inner_join(
            symbol_instances::dsl::symbol_instances
                .on(symbols::dsl::id.eq(symbol_instances::dsl::symbol)),
        )
        .inner_join(projects::dsl::projects.on(symbols::dsl::project_id.eq(projects::dsl::id)))
        .inner_join(objects::dsl::objects.on(objects::dsl::id.eq(symbol_instances::dsl::object_id)))
        .select(symbol_instances::dsl::id)
        .into_boxed::<Pg>();

    query = query.filter(vis.pred("symbols.layer"));
    query = query.filter(vis.pred("symbol_instances.layer"));

    query
}

use super::attribution::belongs_to;
use super::mixins::EphSqlFragment;
use super::reference_test::{and_passes, passes};
use super::relation::{InstanceSet, Relation, RelationName, With};
use super::sql_trace::{CacheBranch, SqlPath, Traced};
use crate::edge::{Edge, RefTest};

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

/// The REFS probe roles as CTE BODIES.  `probe_instance_ids` wraps each in a
/// bounded relation and tests its rows against it (see `ProbeRole::admits`).
///
/// A reference has two ends of different kinds.  Its SOURCE is the instance
/// that encloses it; its TARGET is a symbol, because a reference names a
/// symbol and not one of its instances.  So:
///
/// * `parents = true` -> the INSTANCES that enclose a call site of any of the
///   given child instances' symbols, as `(symbol, id)`;
/// * `false` -> the SYMBOLS called from within any of the given parent
///   instances (every instance of each is then admitted).
///
/// Both match what narrowing keeps (`constrain_by_parent` /
/// `constrain_by_child`), so a probe-resolved set is exactly what those would
/// leave and never drops a row they would have kept.
///
/// MATERIALIZED for the same reason the containment roles are, and after the
/// same failure.  `si.id = ANY($ids)` tells the planner nothing about how long
/// the array is, so on a large bound set it picks a plan that proves emptiness
/// the slow way.  Measured on the kernel: one such probe inside
/// `mod("amdgpu") { macro { func } }` took **11,153 ms to return 0 rows**,
/// while the other three roles in the same concurrent wave finished in 21, 87
/// and 146 ms -- so that single probe was the whole query.  `perf/
/// PROBE_BASELINE.md` records the identical collapse for the HAS roles, 10,559
/// ms as an IN-subquery against 0.5 ms as a CTE; it only ever measured REFS
/// roles with a handful of ids (S4, callers-of one function, 0.9 ms), which is
/// why this shape looked safe.
fn refs_role_cte_body(
    seed: &InstanceSet,
    parents: bool,
    test: RefTest,
    vis: &EphVisibility,
) -> Box<dyn diesel::query_builder::QueryFragment<Pg> + Send> {
    let builder = EphSqlFragment::<diesel::sql_types::BigInt>::builder();
    if parents {
        // The referenced symbols are a semi-join, not a join: a symbol with
        // sixty instances is still one thing referred to, and joining its
        // instances repeated every reference sixty times (`struct
        // task_struct`).  `build_parents_query` binds the same way, for the
        // same reason.
        Box::new(
            builder
                .sql(format!(
                    "SELECT pd.symbol AS symbol, pd.id AS id FROM index.symbol_refs sr \
                     JOIN index.symbol_instances pd ON pd.object_id = sr.from_object \
                       AND {} \
                     WHERE ",
                    belongs_to("sr", "pd")
                ))
                .eph_visibility("sr.layer", vis)
                .sql(" AND ")
                .eph_visibility("pd.layer", vis)
                .sql(
                    " AND sr.to_symbol IN \
                     (SELECT si.symbol FROM index.symbol_instances si WHERE ",
                )
                .eph_visibility("si.layer", vis)
                .sql(" AND ")
                .in_set("si.id", seed)
                .sql(format!("){}", and_passes("sr", test)))
                .build(),
        )
    } else {
        Box::new(
            builder
                .sql(format!(
                    "SELECT sr.to_symbol AS symbol FROM index.symbol_refs sr \
                     JOIN index.symbol_instances pd ON pd.object_id = sr.from_object \
                       AND {} \
                     WHERE ",
                    belongs_to("sr", "pd")
                ))
                .eph_visibility("sr.layer", vis)
                .sql(" AND ")
                .eph_visibility("pd.layer", vis)
                .sql(" AND ")
                .in_set("pd.id", seed)
                .sql(and_passes("sr", test))
                .build(),
        )
    }
}

/// An id list as an [`InstanceSet`], sorted and deduplicated: the binds are
/// part of the SQL-cache key, so the same set must render the same way.
fn canonical_instance_set(ids: &[i64]) -> InstanceSet {
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    InstanceSet::Ids(ids)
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

    /// Capped cardinality probe: fetch up to `cap + 1` instance ids
    /// matching `filter ∧ roles` and classify the result.
    ///
    /// This is the dynamic-cost primitive of probe-driven execution: it is
    /// an id-fetch, NOT a `COUNT(*)` — a probe that comes back at or under
    /// the cap already holds the statement's exact current-instance set
    /// ([`ProbeOutcome::Resolved`]) and never needs re-running, while a
    /// capped probe cost at most cap+1 id rows.
    ///
    /// Runs in Combined visibility through the SQL cache, mirroring
    /// [`Index::resolve_filter_to_ids`]: role subqueries consult
    /// chain-visible rows, so the persistent/eph partition union would not
    /// equal the legacy result.  Every role, REFS and HAS alike, is emitted
    /// as a MATERIALIZED CTE: as an IN-subquery the planner drives the probe
    /// from the outer side, and an EMPTY answer then has no early exit —
    /// 11 s to return nothing on linux (see `has_role_cte_body` and
    /// perf/PROBE_BASELINE.md, S14 vs S15).
    ///
    /// The Resolved id set is complete, so despite the `LIMIT` the outcome
    /// is deterministic: the LIMIT only ever bites in the Capped case,
    /// whose rows are discarded.
    pub async fn probe_instance_ids(
        &self,
        filter: &CompositeFilter,
        roles: Vec<ProbeRole>,
        cap: usize,
        eph: &EphContext,
    ) -> Result<ProbeOutcome> {
        use super::cte::PROBE_OVERFLOW;

        let _span = tracing::info_span!("probe_instance_ids", cap, roles = roles.len()).entered();
        let t0 = std::time::Instant::now();

        let vis = EphVisibility::combined(eph);
        let mut query = build_current_id_query(&vis);
        if let Some(expr) = filter.compose_current(&vis) {
            query = query.filter(expr);
        }

        // Each role is one bounded relation, and the probe's rows are those
        // the role admits: by symbol for a reference role, by instance for a
        // containment one (see `ProbeRole`).
        let role_budget = (cap.max(1) * PROBE_ROLE_ROWS_PER_CAP) as i64;
        let mut relations: Vec<Relation> = Vec::new();
        for role in roles {
            let relation =
                Relation::new(format!("probe_role_{}", relations.len()), role.body(&vis))
                    .bounded(role_budget);
            query = query.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                &role.admits(relation.name()),
            ));
            relations.push(relation);
        }

        // A role that overflowed its budget is not all there, so nothing read
        // through it is an answer: skip the outer query for such a probe.
        // The overflow row the statement appends is what reports it.
        for complete in relations.iter().filter_map(Relation::complete_sql) {
            query = query.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&complete));
        }

        let rows: std::sync::Arc<Vec<i64>> = self
            .cached_load_limited(
                cap as i64 + 1,
                With::new(relations, query.limit(cap as i64 + 1))
                    .or_overflow_row(format!("{PROBE_OVERFLOW}::bigint")),
            )
            .await?;

        let outcome = if rows.len() > cap || rows.contains(&PROBE_OVERFLOW) {
            ProbeOutcome::Capped
        } else {
            let mut ids = rows.as_ref().clone();
            ids.sort_unstable();
            ids.dedup();
            ProbeOutcome::Resolved(ids)
        };
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            rows = rows.len(),
            capped = matches!(outcome, ProbeOutcome::Capped),
            "probe completed",
        );
        Ok(outcome)
    }

    /// Probe a statement BETWEEN resolved neighbours: walk from one, test
    /// the others.
    ///
    /// [`Self::probe_instance_ids`] binds every neighbour as a role, and each
    /// role must fit its budget alone.  That is the right question for one
    /// neighbour and the wrong one for two: `mod("amdgpu") { { "spinlock_t" } }`
    /// has 134 rows between a module that holds 46,500 instances and a type
    /// 15,000 declarations use, and neither side fits.  An intersection needs
    /// ONE side enumerated.
    ///
    /// So `driver` is walked -- its points read under the budget, the
    /// candidates they lead to kept if they pass `filter` -- and every
    /// neighbour in `tested` is checked per candidate, in SQL.  Only the walk
    /// is budgeted: a tested neighbour of any size cannot make the probe say
    /// "too many".  The answer is `Resolved` when the walk was read whole and
    /// the survivors fit the cap, `Capped` otherwise, never a partial set.
    ///
    /// Walking from a neighbour and testing against it are the same relation
    /// (`ProbeNeighbour::walk` / `::test`); a test pins that they agree.
    pub async fn probe_between(
        &self,
        filter: &CompositeFilter,
        driver: &ProbeNeighbour,
        tested: &[ProbeNeighbour],
        cap: usize,
        eph: &EphContext,
    ) -> Result<ProbeOutcome> {
        use super::cte::PROBE_OVERFLOW;

        let _span = tracing::info_span!(
            "probe_between",
            cap,
            driver = driver.len(),
            tested = tested.len()
        )
        .entered();
        let t0 = std::time::Instant::now();

        let vis = EphVisibility::combined(eph);
        let budget = (cap.max(1) * PROBE_ROLE_ROWS_PER_CAP) as i64;

        // The walk, and the candidates it leads to: one arm per kind of
        // relation the edge to the driver accepts.
        let mut relations: Vec<Relation> = Vec::new();
        let mut arms: Vec<Box<dyn diesel::query_builder::QueryFragment<Pg> + Send>> = Vec::new();
        for (walk, admits) in driver.walk(budget, &vis) {
            let mut arm = build_current_id_query(&vis);
            if let Some(expr) = filter.compose_current(&vis) {
                arm = arm.filter(expr);
            }
            arm = arm.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&admits));
            for complete in walk.iter().filter_map(Relation::complete_sql) {
                arm = arm.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&complete));
            }
            arms.push(Box::new(arm.select(diesel::dsl::sql::<(
                diesel::sql_types::BigInt,
                diesel::sql_types::BigInt,
                diesel::sql_types::Integer,
                diesel::sql_types::BigInt,
                diesel::sql_types::BigInt,
                diesel::sql_types::Integer,
            )>(
                "symbols.id AS symbol, symbol_instances.id AS id, \
                 symbol_instances.object_id AS object_id, \
                 symbol_instances.dfs_enter AS dfs_enter, \
                 symbol_instances.dfs_exit AS dfs_exit, \
                 symbol_instances.nesting_level AS nesting_level",
            ))));
            relations.extend(walk);
        }
        anyhow::ensure!(
            !arms.is_empty(),
            "a probe walks from a neighbour it relates to"
        );
        let candidates = Relation::new("probe_candidates", super::relation::UnionOf::new(arms));
        let candidates_name = candidates.name().clone();
        relations.push(candidates);

        let mut survivors = format!("SELECT c.id FROM {candidates_name} c");
        for (k, neighbour) in tested.iter().enumerate() {
            let (steps, test) = neighbour.test(k, &candidates_name, &vis);
            relations.extend(steps);
            survivors.push_str(if k == 0 { " WHERE " } else { " AND " });
            survivors.push_str(&test);
        }
        survivors.push_str(&format!(" LIMIT {}", cap as i64 + 1));

        let rows: std::sync::Arc<Vec<i64>> = self
            .cached_load_limited(
                cap as i64 + 1,
                With::new(relations, ProbeSurvivors { sql: survivors })
                    .or_overflow_row(format!("{PROBE_OVERFLOW}::bigint")),
            )
            .await?;

        let outcome = if rows.len() > cap || rows.contains(&PROBE_OVERFLOW) {
            ProbeOutcome::Capped
        } else {
            let mut ids = rows.as_ref().clone();
            ids.sort_unstable();
            ids.dedup();
            ProbeOutcome::Resolved(ids)
        };
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            rows = rows.len(),
            capped = matches!(outcome, ProbeOutcome::Capped),
            "probe between completed",
        );
        Ok(outcome)
    }

    /// Which rows of one statement relate to some row of its neighbour.
    ///
    /// WHEN THE LISTS CANNOT PROVE AN ABSENCE, THE ENGINE ASKS WHICH ROWS
    /// RELATE.  Narrowing drops a row for want of evidence, and its evidence
    /// is two lists, one from each side, each cut at the read limit.  When
    /// both are cut the drop proves nothing.  But the question narrowing has
    /// is not "list everything between these two statements" -- 12,903
    /// reference occurrences between `mod("amdgpu")` and what in it uses
    /// `spinlock_t` -- it is "which of these rows relate at all".  That set
    /// is no larger than the statement asked about, which fits the cap by
    /// construction, so it cannot overflow.
    ///
    /// `parents` and `children` are the instances of the two statements;
    /// `want` says whose rows the answer names.  The relation is the one the
    /// side reads carry: a reference belongs to the instance that encloses it
    /// and names a symbol (every instance of that symbol is referred to);
    /// containment is between instances.  No listing filter: the neighbour's
    /// own side read never has one, so the union the lists form does not
    /// either, and what a listing leaves out is absent from its rows already.
    ///
    /// The answer is bounded in rows, not in work: a container that refers to
    /// none of the symbols has every reference inside it looked at.  So the
    /// references are read from ONE side into a bounded step
    /// ([`ASK_REFERENCES_PER_CAP`]) -- the side with fewer rows first, the
    /// other if that ran out -- and joined to the other side's extents.  If
    /// both ran out, `whole` is false: the ids are still true, and the caller
    /// is where it was without asking.
    ///
    /// `edge` is what "relate" means here: containment if it accepts it, and
    /// the references that pass its test, read under that test.
    pub async fn which_relate(
        &self,
        parents: &[i64],
        children: &[i64],
        want: AskSide,
        edge: Edge,
        eph: &EphContext,
    ) -> Result<Related> {
        use super::cte::PROBE_OVERFLOW;

        let canonical = |ids: &[i64]| {
            let mut ids = ids.to_vec();
            ids.sort_unstable();
            ids.dedup();
            ids
        };
        let (parents, children) = (canonical(parents), canonical(children));
        if parents.is_empty() || children.is_empty() {
            return Ok(Related {
                ids: vec![],
                whole: true,
            });
        }
        let _span = tracing::info_span!(
            "which_relate",
            parents = parents.len(),
            children = children.len(),
            refs = edge.refs().is_some(),
            has = edge.has()
        )
        .entered();
        let t0 = std::time::Instant::now();
        let vis = EphVisibility::combined(eph);
        let budget: Option<i64> = match eph.read_cap() {
            0 => None,
            cap => Some((cap * ASK_REFERENCES_PER_CAP) as i64),
        };

        let mut ids: Vec<i64> = Vec::new();
        let mut whole = true;
        let mut walked = "";
        if edge.has() {
            let rows: std::sync::Arc<Vec<i64>> = self
                .cached_load(ask_statement(
                    &parents,
                    &children,
                    want,
                    AskStep::Containment,
                    RefTest::EVERY,
                    None,
                    &vis,
                ))
                .await
                .map_err(|e| anyhow::anyhow!("Failed to ask which rows hold: {}", e))?;
            ids.extend(rows.iter().copied());
        }
        if let Some(test) = edge.refs() {
            // Fewer rows first: one file against the thousand things it
            // names is read from the file, a module against one hot type
            // from the type.
            let order = if children.len() <= parents.len() {
                [AskStep::ReferencesToChildren, AskStep::ReferencesInParents]
            } else {
                [AskStep::ReferencesInParents, AskStep::ReferencesToChildren]
            };
            whole = false;
            for step in order {
                let rows: std::sync::Arc<Vec<i64>> = self
                    .cached_load(ask_statement(
                        &parents, &children, want, step, test, budget, &vis,
                    ))
                    .await
                    .map_err(|e| anyhow::anyhow!("Failed to ask which rows refer: {}", e))?;
                if rows.contains(&PROBE_OVERFLOW) {
                    continue;
                }
                ids.extend(rows.iter().copied());
                whole = true;
                walked = match step {
                    AskStep::ReferencesToChildren => "children",
                    _ => "parents",
                };
                break;
            }
        }
        ids.sort_unstable();
        ids.dedup();
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            rows = ids.len(),
            whole,
            walked,
            "which_relate completed",
        );
        Ok(Related { ids, whole })
    }

    /// Resolve a container scope to the `(object_id, lo, hi)` byte-range of
    /// every instance in it.  Content verbs (`search`/`loc`) fuse an enclosing
    /// container into their scan with these: a match is kept iff it lies inside
    /// one of the ranges (same object, `lo <= start_byte < hi`).
    ///
    /// **Degrade-to-unscoped contract:** fusion is a pre-filter, never a
    /// semantic gate — anything this resolve cannot handle cheaply and
    /// faithfully returns `None` (unscoped scan; the composition still
    /// constrains, so results are identical, just unfused):
    /// - `Skip`/`Unscoped` parent — nothing to fuse;
    /// - a condition that composes to no current-query predicate ("no
    ///   constraint" semantics — resolving it would dump the whole index);
    /// - more than [`SCOPE_FUSION_MAX_RANGES`] instances (a broad container:
    ///   inlining tens of thousands of literals would be slower than the
    ///   unscoped scan it replaces);
    /// - any instance with an unbounded `offset_range` (fusion must mirror the
    ///   engine's containment predicate, not guess).
    ///
    /// `Some(vec![])` means the scope genuinely matched nothing => no matches
    /// survive.  Condition-based: it composes the scope's filter directly, so
    /// it never waits for the scope's statement to compute; the
    /// pre-resolved-ids branch is the fast path for an already-computed
    /// parent.  Runs on the caller's connection (populate closures must not
    /// check out a second pooled connection).  `[lo, hi)` follows the stored
    /// `int4range` `[)` convention.
    pub async fn resolve_scope_object_ranges(
        connection: &mut AsyncPgConnection,
        scope: &ScopeContext,
        eph: &EphContext,
    ) -> Result<Option<Vec<(i32, i32, i32)>>> {
        use crate::schema_diesel::*;
        let (ids, filter) = match scope {
            ScopeContext::Scope { ids, filter, .. } => (ids.as_slice(), filter.as_ref()),
            ScopeContext::Absent | ScopeContext::Deferred | ScopeContext::Unscoped => {
                return Ok(None)
            }
        };
        let vis = EphVisibility::combined(eph);
        // Same join shape as `build_current_query` (compose_current predicates
        // target it) but a narrow projection: 12 bytes per row, not 4 models.
        let mut query = symbols::dsl::symbols
            .inner_join(
                symbol_instances::dsl::symbol_instances
                    .on(symbols::dsl::id.eq(symbol_instances::dsl::symbol)),
            )
            .inner_join(projects::dsl::projects.on(symbols::dsl::project_id.eq(projects::dsl::id)))
            .inner_join(
                objects::dsl::objects.on(objects::dsl::id.eq(symbol_instances::dsl::object_id)),
            )
            .select((
                symbol_instances::dsl::object_id,
                symbol_instances::dsl::offset_range,
            ))
            .into_boxed::<Pg>();
        query = query.filter(vis.pred("symbols.layer"));
        query = query.filter(vis.pred("symbol_instances.layer"));
        // The parent is either a not-yet-computed condition (adopt its "ifs")
        // or an already-computed instance-id set — never both, per
        // `build_parent_scope`.  Neither => an empty scope (matched nothing).
        if let Some(f) = filter {
            match f.compose_current(&vis) {
                Some(expr) => query = query.filter(expr),
                // "No constraint" condition: unscoped, NOT everything-resolved.
                None => return Ok(None),
            }
        } else if !ids.is_empty() {
            query = query.filter(symbol_instances::dsl::id.eq_any(ids.to_vec()));
        } else {
            return Ok(Some(Vec::new()));
        }
        let query = query.limit(SCOPE_FUSION_MAX_RANGES + 1);
        let traced = super::sql_trace::record_limited(
            SqlPath::DirectLoad,
            &query,
            SCOPE_FUSION_MAX_RANGES + 1,
        );
        let rows: Vec<(i32, (std::ops::Bound<i32>, std::ops::Bound<i32>))> = query
            .load(&mut *connection)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to resolve scope object ranges: {}", e))?;
        super::sql_trace::note_rows(traced, rows.len());
        if rows.len() as i64 > SCOPE_FUSION_MAX_RANGES {
            return Ok(None);
        }
        let mut out: Vec<(i32, i32, i32)> = Vec::with_capacity(rows.len());
        for (object_id, range) in &rows {
            match crate::offset_range::range_bounds_to_offsets(range) {
                Some((lo, hi)) => out.push((*object_id, lo, hi)),
                None => return Ok(None),
            }
        }
        out.sort_unstable();
        out.dedup();
        Ok(Some(out))
    }
}

/// WHERE A ROW THE ENGINE INSERTS SITS: in the innermost persistent declaration
/// whose TEXT holds it -- narrowest, then deepest in the tree, then earliest.
///
/// An extent is not always text.  The clang indexer has one extent to give a
/// declaration a macro generated: its invocation's.  When the invocation is
/// followed by a typed body,
///
/// ```c
/// #define PF(type, name, p) int blah; type blah_##name(int p)
/// PF(int, send, x) { return helper(x); }
/// ```
///
/// the function `blah_send` runs from the invocation through the body, the
/// invocation lies in its text, and `blah` -- whose extent is the invocation
/// -- lies in its bytes.  The indexer puts `blah` beside the function, where
/// the compiler read it.  So here bytes and tree disagree, and that is the one
/// thing this lookup can see about what a declaration is made of: A DECLARATION
/// WHOSE BYTES LIE IN A WIDER EXTENT THAT DOES NOT CONTAIN IT HAS NO TEXT OF
/// ITS OWN THERE, and a match passes it over.  `x` above is text of
/// `blah_send`.
///
/// "Does not contain it" is asked of the EXTENT, not of one instance: several
/// declarations can share an extent (a family one invocation generated, a file
/// compiled twice under two names), a tree gives what lies in them one parent,
/// and being inside any of them is agreement.
///
/// Without this the match sat in `blah`, outside the function it was typed in,
/// and `func("blah_send") { search("x") }` -- which reads the function's bytes
/// and so finds the text -- placed it in the sibling and reported nothing.
///
/// WHAT IT STILL CANNOT SEE.  The indexer's law is wider: a generated
/// declaration contains only what the compiler read inside it, whether or not
/// its bytes agree with the tree.  An instance row does not say it was
/// generated, so a match in `KHASH_INIT(x, int, my_hash)` at file level still
/// lands in one of the functions that invocation generated, where the indexer
/// would put a reference in the file.  That one is inside everything that
/// contains the invocation, so no scoped search loses it.
///
/// Expects the row as `t(object_id, start_off, end_off)` and yields
/// `own(nesting_level, dfs_enter)`, NULL when no declaration holds it.  One
/// index scan per row, as before: the candidates are the handful of extents
/// around the match, and the test is among those alone.
const PLACED_IN_LATERAL: &str = "\
    LEFT JOIN LATERAL ( \
        WITH around AS MATERIALIZED ( \
            SELECT si.nesting_level, si.dfs_enter, si.dfs_exit, si.offset_range \
            FROM index.symbol_instances si \
            WHERE si.object_id = t.object_id \
              AND si.layer > 0 \
              AND si.offset_range @> int4range(t.start_off, t.end_off) \
        ) \
        SELECT c.nesting_level, c.dfs_enter \
        FROM around c \
        WHERE NOT EXISTS ( \
            SELECT 1 FROM around wider \
            WHERE wider.offset_range @> c.offset_range \
              AND wider.offset_range <> c.offset_range \
              AND NOT EXISTS ( \
                  SELECT 1 FROM around holds \
                  WHERE holds.offset_range = wider.offset_range \
                    AND holds.dfs_enter < c.dfs_enter \
                    AND c.dfs_enter < holds.dfs_exit)) \
        ORDER BY upper(c.offset_range) - lower(c.offset_range) ASC, \
                 c.nesting_level DESC, c.dfs_enter ASC LIMIT 1 \
    ) own ON TRUE";

/// WHICH RULE PLACED A CACHED LAYER'S ROWS.  A layer is cached with its rows
/// already placed, so the rule is part of what the layer holds, and this is
/// folded into every layer cache key.  Change `PLACED_IN_LATERAL`, change
/// this: layers placed by the old rule then never hit again and age out,
/// where they would otherwise keep answering by it until the next upload.
const PLACEMENT_RULE: &[u8] = b"placed-in:text-agrees-with-tree";

/// Cap on how many container instances scope-fusion will inline into the
/// content-scan SQL.  Above this, fusion degrades to the unscoped scan (see
/// [`Index::resolve_scope_object_ranges`]) — correct either way, and a broad
/// container's literal list would cost more than it saves.  Tunable.
pub const SCOPE_FUSION_MAX_RANGES: i64 = 1024;

// ============================================================================
// Shared query builders — used by both find_symbol and find_*_instance_ids
// ============================================================================

fn build_parents_query(
    source_ids: Vec<i64>,
    test: RefTest,
    vis: &EphVisibility,
) -> ParentsQuery<'static> {
    use crate::schema_diesel::*;
    use diesel::sql_types::Bool;

    let parent_decls = PARENT_DECLS_ALIAS;
    let parent_symbols = PARENT_SYMBOLS_ALIAS;

    // This is now the ONLY thing tying the references to the caller's
    // instances: the query no longer joins the referenced symbol's own rows,
    // so `to_symbol ∈ symbols(source_ids)` is load bearing rather than the
    // redundant planner hint it used to be.  It keeps that role too — it is
    // what drives `symbol_refs_to_symbol_idx` from the source symbols
    // (measured 933ms → 10ms when it was introduced).
    let to_symbol_probe = EphSqlFragment::<Bool>::builder()
        .sql(
            "symbol_refs.to_symbol IN (\
                SELECT si2.symbol FROM index.symbol_instances si2 WHERE ",
        )
        .eph_visibility("si2.layer", vis)
        .sql(" AND si2.id = ANY(")
        .bind(source_ids)
        .sql("))")
        .build();

    let query = symbol_refs::dsl::symbol_refs
        .inner_join(
            parent_decls.on(parent_decls
                .field(symbol_instances::dsl::object_id)
                .eq(symbol_refs::dsl::from_object)),
        )
        .inner_join(
            parent_symbols.on(parent_symbols
                .field(symbols::dsl::id)
                .eq(parent_decls.field(symbol_instances::dsl::symbol))),
        )
        // Descendants by DFS interval rather than by range containment: the
        // ranges cannot order what a macro generates, since it all shares one
        // extent.  Both sides are already pinned to the same object above, and
        // the numbering is per object.
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&belongs_to(
            "symbol_refs",
            "parent_decls",
        )))
        .filter(to_symbol_probe)
        // Ephemeral visibility — canonical and aliased tables, rendered by
        // the partition token (records columns for the eph-branch guard).
        // The referenced symbol's own visibility is not checked here because
        // its rows are not read here: `to_symbol_probe` resolves it through
        // `source_ids`, whose instances passed this same predicate in
        // `select_current`.
        .filter(vis.pred("symbol_refs.layer"))
        .filter(vis.pred("parent_decls.layer"))
        .filter(vis.pred("parent_symbols.layer"))
        .select((
            SymbolRef::as_select(),
            parent_decls.fields(crate::schema_diesel::symbol_instances::all_columns),
        ))
        .into_boxed::<Pg>();
    under_test(query, test)
}

/// A boxed read of `symbol_refs`, narrowed to the references `test` admits:
/// the read itself when every row passes (see `reference_test`).
fn under_test<'a, Q>(query: Q, test: RefTest) -> Q
where
    Q: diesel::query_dsl::methods::FilterDsl<
        diesel::expression::SqlLiteral<diesel::sql_types::Bool>,
        Output = Q,
    >,
{
    match passes("symbol_refs", test) {
        Some(sql) => query.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&sql)),
        None => query,
    }
}

/// What the `parents` instances refer to: one row per reference and enclosing
/// declaration (see `ChildSelectionTuple`).  Both readers of the relation go
/// through it -- the children family in [`Index::find_symbol`] and the derive
/// read in [`Index::find_child_instance_ids`] -- so what a statement derives
/// and what it is narrowed by cannot disagree, under whatever test they read.
fn build_children_query(
    parents: &InstanceSet,
    test: RefTest,
    vis: &EphVisibility,
) -> ChildrenQuery<'static> {
    use crate::schema_diesel::*;

    let parent_decls = PARENT_DECLS_ALIAS;
    let parent_symbols = PARENT_SYMBOLS_ALIAS;

    let query = symbol_refs::dsl::symbol_refs
        .inner_join(symbols::dsl::symbols.on(symbol_refs::dsl::to_symbol.eq(symbols::id)))
        .inner_join(
            parent_decls.on(parent_decls
                .field(symbol_instances::dsl::object_id)
                .eq(symbol_refs::dsl::from_object)),
        )
        // Descendants by DFS interval; ranges cannot order what a macro
        // generates, since it all shares one extent.
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&belongs_to(
            "symbol_refs",
            "parent_decls",
        )))
        .filter(parents.holds("parent_decls.id"))
        .inner_join(
            parent_symbols.on(parent_symbols
                .field(symbols::dsl::id)
                .eq(parent_decls.field(symbol_instances::dsl::symbol))),
        )
        .inner_join(
            objects::dsl::objects
                .on(objects::dsl::id.eq(parent_decls.field(symbol_instances::dsl::object_id))),
        )
        // Ephemeral visibility — canonical and aliased tables, rendered by
        // the partition token (records columns for the eph-branch guard).
        .filter(vis.pred("symbol_refs.layer"))
        .filter(vis.pred("symbols.layer"))
        .filter(vis.pred("parent_decls.layer"))
        .filter(vis.pred("parent_symbols.layer"))
        .select((
            parent_symbols.fields(crate::schema_diesel::symbols::all_columns),
            Symbol::as_select(),
            parent_decls.fields(crate::schema_diesel::symbol_instances::all_columns),
            SymbolRef::as_select(),
            Object::as_select(),
        ))
        .into_boxed::<Pg>();
    under_test(query, test)
}

/// The scope of a children read: the referenced symbol has an instance in
/// `scope`.
///
/// A READ OF WHAT THE PARENTS REFERENCE STARTS FROM THE PARENTS.  Said plainly
/// (`symbol_refs.to_symbol IN (…)`), the scope is an index condition, and the
/// planner starts from it: scope instance -> its symbol -> every reference to
/// that symbol anywhere -> is it inside a parent?  `struct device` has 20,906
/// references, and `"schedule" { }` read every reference to `current` and
/// `NULL` in the kernel to keep the 220 written in one function.
///
/// The `+ 0` makes the test a filter and nothing else, so the only place a
/// plan can start is the parents (at most the read cap, by primary key) and
/// the work is bounded by what the parents contain.
///
/// Measured on the Linux index when the hint was introduced: `{ "device" }`
/// 12.9 s -> 25 ms, `macro { "task_struct" }` 89 ms -> 8 ms.
fn children_in_scope(
    scope: &InstanceSet,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::Bool> {
    EphSqlFragment::<diesel::sql_types::Bool>::builder()
        .sql(
            "symbol_refs.to_symbol + 0 IN (\
                SELECT si2.symbol FROM index.symbol_instances si2 WHERE ",
        )
        .eph_visibility("si2.layer", vis)
        .sql(" AND ")
        .in_set("si2.id", scope)
        .sql(")")
        .build()
}

fn build_has_parents_query(source_ids: Vec<i64>, vis: &EphVisibility) -> HasParentsQuery<'static> {
    use crate::schema_diesel::*;

    let container_instance = CONTAINER_INSTANCE_ALIAS;
    let container_symbol = CONTAINER_SYMBOL_ALIAS;
    let container_type = CONTAINER_TYPE_ALIAS;

    symbol_instances::dsl::symbol_instances
        .inner_join(symbols::dsl::symbols.on(symbol_instances::dsl::symbol.eq(symbols::dsl::id)))
        .inner_join(
            symbol_types::dsl::symbol_types.on(symbols::dsl::symbol_type.eq(symbol_types::dsl::id)),
        )
        .filter(symbol_instances::dsl::id.eq_any(source_ids))
        .inner_join(
            container_instance.on(container_instance
                .field(symbol_instances::dsl::object_id)
                .eq(symbol_instances::dsl::object_id)),
        )
        .inner_join(
            container_symbol.on(container_symbol
                .field(symbols::dsl::id)
                .eq(container_instance.field(symbol_instances::dsl::symbol))),
        )
        .inner_join(
            container_type.on(container_type
                .field(symbol_types::dsl::id)
                .eq(container_symbol.field(symbols::dsl::symbol_type))),
        )
        // Descendants by DFS interval.  The strict `<` on both sides excludes
        // the instance itself, so the old id inequality is redundant, and the
        // symbol_types.level comparison is gone entirely -- depth is carried
        // per instance now, not inferred from what kind of symbol it is.
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
            "container_instances.dfs_enter < symbol_instances.dfs_enter \
             AND symbol_instances.dfs_enter < container_instances.dfs_exit",
        ))
        // Ephemeral visibility — source and aliased (container) tables,
        // rendered by the partition token.
        .filter(vis.pred("symbols.layer"))
        .filter(vis.pred("symbol_instances.layer"))
        .filter(vis.pred("container_symbols.layer"))
        .filter(vis.pred("container_instances.layer"))
        .select((
            Symbol::as_select(),
            SymbolInstance::as_select(),
            container_symbol.fields(crate::schema_diesel::symbols::all_columns),
            container_instance.fields(crate::schema_diesel::symbol_instances::all_columns),
        ))
        .into_boxed::<Pg>()
}

/// Containment join tree shared by the probe-role CTE bodies: canonical
/// `symbol_instances`/`symbols`/`symbol_types` is the CONTAINED side, the
/// `container_*` aliases the containing side (same object, container's
/// offset range covers the row's, container's type level ≥ the row's).
/// `seed_container` picks which side the bound ids constrain; the returned
/// query selects the OTHER side's instances, as `(symbol, id)` (see
/// `instance_member_sql`).  Emitted only inside a
/// materialised relation (see `Relation`) — as a plain IN-subquery the planner
/// mis-drives this shape (perf/PROBE_BASELINE.md, S6/S7).
fn has_role_cte_body(
    seed: &InstanceSet,
    seed_container: bool,
    vis: &EphVisibility,
) -> Box<dyn diesel::query_builder::QueryFragment<Pg> + Send> {
    use crate::schema_diesel::*;

    let container_instance = CONTAINER_INSTANCE_ALIAS;
    let container_symbol = CONTAINER_SYMBOL_ALIAS;
    let container_type = CONTAINER_TYPE_ALIAS;

    let base = symbol_instances::dsl::symbol_instances
        .inner_join(symbols::dsl::symbols.on(symbol_instances::dsl::symbol.eq(symbols::dsl::id)))
        .inner_join(
            symbol_types::dsl::symbol_types.on(symbols::dsl::symbol_type.eq(symbol_types::dsl::id)),
        )
        .inner_join(
            container_instance.on(container_instance
                .field(symbol_instances::dsl::object_id)
                .eq(symbol_instances::dsl::object_id)),
        )
        .inner_join(
            container_symbol.on(container_symbol
                .field(symbols::dsl::id)
                .eq(container_instance.field(symbol_instances::dsl::symbol))),
        )
        .inner_join(
            container_type.on(container_type
                .field(symbol_types::dsl::id)
                .eq(container_symbol.field(symbols::dsl::symbol_type))),
        )
        // Descendants by DFS interval.  The strict `<` on both sides excludes
        // the instance itself, so the old id inequality is redundant, and the
        // symbol_types.level comparison is gone entirely -- depth is carried
        // per instance now, not inferred from what kind of symbol it is.
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
            "container_instances.dfs_enter < symbol_instances.dfs_enter \
             AND symbol_instances.dfs_enter < container_instances.dfs_exit",
        ))
        // Subquery position: candidate-set membership, not selected rows.
        .filter(vis.subquery_pred("symbol_instances.layer"))
        .filter(vis.subquery_pred("container_instances.layer"));

    if seed_container {
        // HasChildrenOf: containers are bound, the contained INSTANCES come out.
        Box::new(
            base.filter(seed.holds("container_instances.id"))
                .select((symbol_instances::dsl::symbol, symbol_instances::dsl::id))
                .into_boxed::<Pg>(),
        )
    } else {
        // HasParentsOf: contained rows are bound, the container INSTANCES come out.
        Box::new(
            base.filter(seed.holds("symbol_instances.id"))
                .select((
                    container_instance.field(symbol_instances::dsl::symbol),
                    container_instance.field(symbol_instances::dsl::id),
                ))
                .into_boxed::<Pg>(),
        )
    }
}

/// The outer query's membership test for a role that hands over instances:
/// the containment roles, and "what refers to these".
///
/// WHAT A CONTAINER HOLDS IS INSTANCES, AND WHAT REFERS IS AN INSTANCE.  The
/// second is the same mistake found later: one of the 359 instances of
/// `struct device` holds a `spinlock_t`, the role handed over the symbol, and
/// all 359 came out as referring to it.
///
/// The worklist narrows containment per
/// instance (`constrain_by_parent`: the child instance the has-edge names), so
/// the probe does too.  Matching the symbol instead kept every instance of
/// each symbol found in the container, and one name can have thousands: on the
/// kernel `init_module` has 9,714, one per driver, so
/// `file("…/bt-bmc.c") has { func("init_module") }` probed to "too many" with
/// the file bound, and the statement stayed capped with no result.
///
/// Spelled as a pair with the symbol on purpose.  The instance id alone is the
/// same set, and plans badly: as `symbol_instances.id IN (SELECT id …)` the
/// planner crossed the role with the name's symbols before looking at an
/// instance (140 ms for `schedule` in a 9,900-instance header, against 21 ms),
/// and with a separate `symbols.id IN (…)` beside it one probe took 76 s.  The
/// pair keeps the plan the symbol-only test had -- role, then symbols by
/// primary key -- and lets the instance id filter the instances it reaches.
/// Measured on the kernel, eight container/predicate shapes, warm.
fn instance_member_sql(role: &RelationName) -> String {
    role.holds("(symbols.id, symbol_instances.id)", "symbol, id")
}

/// A resolved neighbour of the statement a probe is about, for
/// [`Index::probe_between`]: its instances, which side of the statement it is
/// on, and the kinds of relation the edge between them accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeNeighbour {
    ids: Vec<i64>,
    /// The neighbour is the statement's parent: the statement's rows are what
    /// it holds or refers to.  Otherwise it is a child: the statement's rows
    /// are what holds it or refers to it.
    parent_side: bool,
    /// The edge between the statement and this neighbour: walking from the
    /// neighbour and testing against it both read the references its test
    /// admits, and containment if it accepts it.
    edge: Edge,
}

impl ProbeNeighbour {
    /// The statement's parent, related along `edge`.
    pub fn parent(ids: Vec<i64>, edge: Edge) -> Self {
        Self::new(ids, true, edge)
    }

    /// One of the statement's children.
    pub fn child(ids: Vec<i64>, edge: Edge) -> Self {
        Self::new(ids, false, edge)
    }

    fn new(mut ids: Vec<i64>, parent_side: bool, edge: Edge) -> Self {
        // The binds are part of the SQL-cache key.
        ids.sort_unstable();
        ids.dedup();
        Self {
            ids,
            parent_side,
            edge,
        }
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    fn seed(&self) -> InstanceSet {
        InstanceSet::Ids(self.ids.clone())
    }

    /// WALKING FROM this neighbour: the relations that enumerate what it
    /// leads to, each paired with the test that admits a row of the current
    /// query (`symbols` / `symbol_instances`) by it.
    ///
    /// Only the first relation of each kind is budgeted, and it is budgeted
    /// on what the walk READS: for "what refers to this", the references
    /// themselves, before they fan out into every declaration around them
    /// (`spinlock_t`: 5,001 references, 21,044 pairs).  Counted after the
    /// fan-out, a name with a few thousand uses can never drive.
    fn walk(&self, budget: i64, vis: &EphVisibility) -> Vec<(Vec<Relation>, String)> {
        let seed = self.seed();
        let mut kinds = Vec::new();
        let refs = self.edge.refs();
        if let (Some(test), true) = (refs, self.parent_side) {
            let referred = Relation::new(
                "probe_walk_referred",
                refs_role_cte_body(&seed, false, test, vis),
            )
            .bounded(budget);
            let admits = referred.name().holds("symbols.id", "symbol");
            kinds.push((vec![referred], admits));
        }
        if let (Some(test), false) = (refs, self.parent_side) {
            let points = Relation::new(
                "probe_walk_points",
                EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                    .sql(
                        "SELECT sr.from_object AS object_id, sr.dfs_enter AS dfs_enter, \
                                sr.relation AS relation, sr.nesting_level AS nesting_level \
                         FROM index.symbol_refs sr WHERE ",
                    )
                    .eph_visibility("sr.layer", vis)
                    .sql(
                        " AND sr.to_symbol IN \
                         (SELECT si.symbol FROM index.symbol_instances si WHERE ",
                    )
                    .eph_visibility("si.layer", vis)
                    .sql(" AND ")
                    .in_set("si.id", &seed)
                    .sql(format!("){}", and_passes("sr", test)))
                    .build(),
            )
            .bounded(budget);
            let around = Relation::new(
                "probe_walk_referring",
                EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                    .sql(format!(
                        "SELECT pd.symbol AS symbol, pd.id AS id FROM {points} pt \
                         JOIN index.symbol_instances pd ON pd.object_id = pt.object_id \
                           AND {inside} \
                         WHERE ",
                        points = points.name(),
                        inside = belongs_to("pt", "pd")
                    ))
                    .eph_visibility("pd.layer", vis)
                    .sql(format!(
                        " AND {}",
                        points.complete_sql().expect("the walk is bounded")
                    ))
                    .build(),
            );
            let admits = instance_member_sql(around.name());
            kinds.push((vec![points, around], admits));
        }
        if self.edge.has() {
            let name = if self.parent_side {
                "probe_walk_held"
            } else {
                "probe_walk_holding"
            };
            let related = Relation::new(name, has_role_cte_body(&seed, self.parent_side, vis))
                .bounded(budget);
            let admits = instance_member_sql(related.name());
            kinds.push((vec![related], admits));
        }
        kinds
    }

    /// TESTING AGAINST this neighbour: the relations that decide, for the
    /// rows of `candidates` (`symbol, id, object_id, dfs_enter, dfs_exit`),
    /// which of them relate to it, and the test on a candidate `c`.
    ///
    /// The spellings are the ones that planned well on the kernel
    /// (`perf/PROBE_BASELINE.md`, "Walk and test"): the neighbour's extents
    /// in a relation of their own; a reference test once per distinct
    /// candidate symbol as `LATERAL (… LIMIT 1)`; containment as a join to
    /// the extents.  A plain `EXISTS` hashed every reference the neighbour
    /// makes (823,002 for a module), and a lateral over the base tables took
    /// 6.5 s for a question this shape answers in 0.1 s.
    fn test(
        &self,
        k: usize,
        candidates: &RelationName,
        vis: &EphVisibility,
    ) -> (Vec<Relation>, String) {
        let seed = self.seed();
        let mut relations = Vec::new();
        let mut tests: Vec<String> = Vec::new();

        let extents = Relation::new(
            format!("probe_test_{k}_extents"),
            EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                .sql(
                    "SELECT x.symbol AS symbol, x.object_id AS object_id, \
                            x.dfs_enter AS dfs_enter, x.dfs_exit AS dfs_exit, \
                            x.nesting_level AS nesting_level \
                     FROM index.symbol_instances x WHERE ",
                )
                .eph_visibility("x.layer", vis)
                .sql(" AND ")
                .in_set("x.id", &seed)
                .build(),
        );
        let extents_name = extents.name().clone();
        relations.push(extents);

        if self.edge.has() {
            // Containment either way is a join of two sets of extents on the
            // object they are in.
            let (outer, inner) = if self.parent_side {
                ("n", "c")
            } else {
                ("c", "n")
            };
            let held = Relation::new(
                format!("probe_test_{k}_has"),
                EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                    .sql(format!(
                        "SELECT c.id AS id FROM {candidates} c JOIN {extents_name} n \
                           ON n.object_id = c.object_id \
                          AND {outer}.dfs_enter < {inner}.dfs_enter \
                          AND {inner}.dfs_enter < {outer}.dfs_exit"
                    ))
                    .build(),
            );
            tests.push(held.name().holds("c.id", "id"));
            relations.push(held);
        }
        let refs = self.edge.refs();
        if let (Some(test), true) = (refs, self.parent_side) {
            // The neighbour refers to the candidate's SYMBOL: asked once per
            // symbol, from the symbol (the one indexed way in).
            let referred = Relation::new(
                format!("probe_test_{k}_refs"),
                EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                    .sql(format!(
                        "SELECT d.symbol AS symbol FROM (SELECT DISTINCT symbol FROM {candidates}) d \
                         CROSS JOIN LATERAL (SELECT 1 FROM index.symbol_refs sr JOIN {extents_name} n \
                             ON n.object_id = sr.from_object \
                            AND {inside} \
                           WHERE ",
                        inside = belongs_to("sr", "n")
                    ))
                    .eph_visibility("sr.layer", vis)
                    .sql(format!(
                        " AND sr.to_symbol = d.symbol{} LIMIT 1) hit",
                        and_passes("sr", test)
                    ))
                    .build(),
            );
            tests.push(referred.name().holds("c.symbol", "symbol"));
            relations.push(referred);
        }
        if let (Some(test), false) = (refs, self.parent_side) {
            // The candidate INSTANCE encloses a reference to one of the
            // neighbour's symbols: asked per candidate and symbol, which is
            // one probe of the references' unique index.
            let refers = Relation::new(
                format!("probe_test_{k}_refs"),
                EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                    .sql(format!(
                        "SELECT c.id AS id FROM {candidates} c \
                         CROSS JOIN (SELECT DISTINCT symbol FROM {extents_name}) n \
                         CROSS JOIN LATERAL (SELECT 1 FROM index.symbol_refs sr WHERE "
                    ))
                    .eph_visibility("sr.layer", vis)
                    .sql(format!(
                        " AND sr.to_symbol = n.symbol AND sr.from_object = c.object_id \
                           AND {}{} \
                         LIMIT 1) hit",
                        belongs_to("sr", "c"),
                        and_passes("sr", test)
                    ))
                    .build(),
            );
            tests.push(refers.name().holds("c.id", "id"));
            relations.push(refers);
        }
        (relations, format!("({})", tests.join(" OR ")))
    }
}

/// The last step of [`Index::probe_between`]: the candidates that pass every
/// tested neighbour.  Raw SQL over the statement's relations; one id column.
struct ProbeSurvivors {
    sql: String,
}

impl diesel::query_builder::QueryId for ProbeSurvivors {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl diesel::query_builder::Query for ProbeSurvivors {
    type SqlType = diesel::sql_types::BigInt;
}

impl diesel::query_builder::QueryFragment<Pg> for ProbeSurvivors {
    fn walk_ast<'b>(
        &'b self,
        mut out: diesel::query_builder::AstPass<'_, 'b, Pg>,
    ) -> diesel::QueryResult<()> {
        out.push_sql(&self.sql);
        Ok(())
    }
}

/// A semi-join constraint a probe binds a resolved neighbour's instance
/// ids into (see [`Index::probe_instance_ids`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeRole {
    /// Probe rows' SYMBOLS must be referred to from within these instances.
    /// What a reference names is a symbol, so this role matches at SYMBOL
    /// level, as narrowing does: every instance of a symbol referred to is
    /// kept.  The references are those the test admits, here and below.
    RefsChildrenOf(Vec<i64>, RefTest),
    /// Probe rows must enclose a reference to one of these instances'
    /// symbols.  What refers is the instance around the reference, so this
    /// role matches at INSTANCE level (see `instance_member_sql`).
    RefsParentsOf(Vec<i64>, RefTest),
    /// Probe rows must be contained in these instances.  Containment is
    /// between instances, so the HAS roles match at INSTANCE level too.
    HasChildrenOf(Vec<i64>),
    /// Probe rows must contain these instances.
    HasParentsOf(Vec<i64>),
}

impl ProbeRole {
    /// The role as the body of a relation: what the bound instances lead to.
    fn body(
        &self,
        vis: &EphVisibility,
    ) -> Box<dyn diesel::query_builder::QueryFragment<Pg> + Send> {
        let ids = |ids: &Vec<i64>| InstanceSet::Ids(ids.clone());
        match self {
            ProbeRole::RefsChildrenOf(seed, test) => {
                refs_role_cte_body(&ids(seed), false, *test, vis)
            }
            ProbeRole::RefsParentsOf(seed, test) => {
                refs_role_cte_body(&ids(seed), true, *test, vis)
            }
            ProbeRole::HasChildrenOf(seed) => has_role_cte_body(&ids(seed), true, vis),
            ProbeRole::HasParentsOf(seed) => has_role_cte_body(&ids(seed), false, vis),
        }
    }

    /// The test a probe row passes to be admitted by the role's relation: by
    /// symbol for what is referred to, by instance for everything else.
    fn admits(&self, relation: &RelationName) -> String {
        match self {
            ProbeRole::RefsChildrenOf(..) => relation.holds("symbols.id", "symbol"),
            ProbeRole::RefsParentsOf(..)
            | ProbeRole::HasChildrenOf(_)
            | ProbeRole::HasParentsOf(_) => instance_member_sql(relation),
        }
    }
}

/// How many role rows a probe may read per row of its cap.
///
/// A probe resolves a statement to at most `cap` instances, and it gets there
/// through its roles: every (reference, container) pair of the neighbours it
/// is refined by.  A role costs what it reads, so it reads at most
/// `cap * PROBE_ROLE_ROWS_PER_CAP` rows; past that the probe answers
/// `Capped` without looking further (see `Relation::bounded`).
///
/// Ten, measured on the kernel at the default cap of 1000: reading 10,001
/// role rows takes 40-300 ms for the hottest names there are (`device`,
/// `inode`, `NULL`, `u32`, `task_struct`), against 17 s to 60 s+ for reading
/// them all.  A reference sits in about three containers, so the budget is a
/// neighbour with some 3,000 references: beyond that it is too hot to refine
/// by, and the statement is derived under the read cap instead.
pub const PROBE_ROLE_ROWS_PER_CAP: usize = 10;

/// Whose rows [`Index::which_relate`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskSide {
    /// The parents that refer to, or hold, one of the children.
    Parents,
    /// The children that one of the parents refers to, or holds.
    Children,
}

/// One row of [`Index::instances_matching`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedInstance {
    pub instance: i64,
    pub symbol: i64,
    pub name: String,
    pub symbol_type: i32,
    pub project: i32,
}

/// What the index of one project was observed to state when it was uploaded
/// ([`Index::what_projects_state`]).
///
/// AN INDEX THAT STATES NOTHING CANNOT BE ASKED BY WHAT IT DID NOT STATE.  A
/// role word answers nothing on an index whose references state no role, and
/// a relation word answers nothing on one that has no such rows; either
/// answer looks like a fact about the code and is one about the index.
/// These are observations of the upload, never claims about an indexer.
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

/// What [`Index::which_relate`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Related {
    /// Rows that relate (sorted).  Every one is true whatever `whole` says.
    pub ids: Vec<i64>,
    /// These are all of them.  False when the references could not be read
    /// within the budget from either side: the rest is not known.
    pub whole: bool,
}

/// How many references [`Index::which_relate`] may read per row of the cap.
///
/// The ask reads the references on one side of the question -- those to the
/// children's symbols, or those inside the parents -- and joins them to the
/// other side.  Measured on the kernel, warm: 167,488 references to the 129
/// symbols between `mod("amdgpu")` and `spinlock_t` in 70 ms, the 823,002
/// inside the module in 212 ms.  Two hundred per cap row is 200,000 at the
/// default cap: about 85 ms to read, and no more than twice that when the
/// first side runs out and the second is tried.  Past it the ask answers
/// "not known" and narrowing marks the statement incomplete, as it did
/// before there was an ask.
pub const ASK_REFERENCES_PER_CAP: usize = 200;

/// One statement of [`Index::which_relate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AskStep {
    /// Join the two sets of extents.
    Containment,
    /// Read the references to the children's symbols, find the parents
    /// around them.
    ReferencesToChildren,
    /// Read the references inside the parents, keep those to the children's
    /// symbols.
    ReferencesInParents,
}

/// `WITH <the two statements' rows, the references read> <the rows wanted>`.
///
/// The spellings follow what planned well for the probe (see
/// `ProbeNeighbour`): each side's rows in a materialised relation of their
/// own, the one bounded read driven from an index (`to_symbol`, or
/// `(from_object, dfs_enter)`), and a plain join after it.
fn ask_statement(
    parents: &[i64],
    children: &[i64],
    want: AskSide,
    step: AskStep,
    test: RefTest,
    budget: Option<i64>,
    vis: &EphVisibility,
) -> With<ProbeSurvivors> {
    let parent_set = InstanceSet::Ids(parents.to_vec());
    let child_set = InstanceSet::Ids(children.to_vec());
    let bounded = |relation: Relation| match budget {
        Some(budget) => relation.bounded(budget),
        None => relation,
    };
    let mut relations = vec![
        Relation::new(
            "ask_parents",
            EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                .sql(
                    "SELECT x.id AS id, x.object_id AS object_id, \
                            x.dfs_enter AS dfs_enter, x.dfs_exit AS dfs_exit, \
                            x.nesting_level AS nesting_level \
                     FROM index.symbol_instances x WHERE ",
                )
                .eph_visibility("x.layer", vis)
                .sql(" AND ")
                .in_set("x.id", &parent_set)
                .build(),
        ),
        Relation::new(
            "ask_children",
            EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                .sql(
                    "SELECT y.id AS id, y.symbol AS symbol, y.object_id AS object_id, \
                            y.dfs_enter AS dfs_enter \
                     FROM index.symbol_instances y WHERE ",
                )
                .eph_visibility("y.layer", vis)
                .sql(" AND ")
                .in_set("y.id", &child_set)
                .build(),
        ),
    ];
    // A child inside a parent: containment between two instances.
    const HELD: &str = "p.object_id = t.object_id \
                        AND p.dfs_enter < t.dfs_enter AND t.dfs_enter < p.dfs_exit";
    // A reference that belongs to a parent.
    let referred = format!("p.object_id = t.object_id AND {}", belongs_to("t", "p"));
    let sql = match step {
        AskStep::Containment => {
            let wanted = match want {
                AskSide::Parents => "p.id",
                AskSide::Children => "t.id",
            };
            format!("SELECT DISTINCT {wanted} FROM ask_parents p JOIN ask_children t ON {HELD}")
        }
        AskStep::ReferencesToChildren => {
            let points = bounded(Relation::new(
                "ask_points",
                EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                    .sql(
                        "SELECT sr.from_object AS object_id, sr.dfs_enter AS dfs_enter, \
                                sr.to_symbol AS symbol, sr.relation AS relation, \
                                sr.nesting_level AS nesting_level \
                         FROM index.symbol_refs sr WHERE ",
                    )
                    .eph_visibility("sr.layer", vis)
                    .sql(format!(
                        " AND sr.to_symbol IN (SELECT DISTINCT symbol FROM ask_children){}",
                        and_passes("sr", test)
                    ))
                    .build(),
            ));
            let complete = points
                .complete_sql()
                .map(|sql| format!(" AND {sql}"))
                .unwrap_or_default();
            relations.push(points);
            match want {
                AskSide::Parents => format!(
                    "SELECT DISTINCT p.id FROM ask_points t JOIN ask_parents p ON {referred} \
                     WHERE TRUE{complete}"
                ),
                AskSide::Children => format!(
                    "SELECT y.id FROM ask_children y WHERE y.symbol IN \
                       (SELECT t.symbol FROM ask_points t JOIN ask_parents p ON {referred}){complete}"
                ),
            }
        }
        AskStep::ReferencesInParents => {
            let inside = bounded(Relation::new(
                "ask_inside",
                EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                    .sql(format!(
                        "SELECT p.id AS id, t.to_symbol AS symbol \
                         FROM ask_parents p JOIN index.symbol_refs t \
                           ON t.from_object = p.object_id \
                          AND {} \
                         WHERE ",
                        belongs_to("t", "p")
                    ))
                    .eph_visibility("t.layer", vis)
                    .sql(and_passes("t", test))
                    .build(),
            ));
            let complete = inside
                .complete_sql()
                .map(|sql| format!(" AND {sql}"))
                .unwrap_or_default();
            relations.push(inside);
            match want {
                AskSide::Parents => format!(
                    "SELECT DISTINCT i.id FROM ask_inside i WHERE i.symbol IN \
                       (SELECT symbol FROM ask_children){complete}"
                ),
                AskSide::Children => format!(
                    "SELECT y.id FROM ask_children y WHERE y.symbol IN \
                       (SELECT symbol FROM ask_inside){complete}"
                ),
            }
        }
    };
    With::new(relations, ProbeSurvivors { sql })
        .or_overflow_row(format!("{}::bigint", super::cte::PROBE_OVERFLOW))
}

/// What a capped cardinality probe learned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// At most `cap` rows exist; these are ALL of them (sorted, deduped) —
    /// the probe result IS the statement's exact current-instance set.
    Resolved(Vec<i64>),
    /// More than `cap` rows exist, or a role ran past its budget before the
    /// probe could tell; the fetched sample was discarded.
    Capped,
}

#[derive(Clone)]
pub struct Index {
    pub(super) pool: bb8::Pool<AsyncPgConnection>,
    /// Stored for test helpers that need sync DDL connections (migrations, batch_execute).
    database_url: Option<String>,
    /// In-RAM SQL result cache; see [`super::sql_cache`] module docs.  All
    /// clones of an `Index` share one cache (Arc), mirroring the shared pool.
    sql_cache: std::sync::Arc<super::sql_cache::SqlResultCache>,
}

/// Default budget for the SQL result cache (256 MiB) — used by the server
/// (`--sql-cache-bytes` default) and by the test harness, which enables the
/// cache explicitly.  Plain constructors (`from_pool`, `connect`) create a
/// DISABLED cache: correctness of a warm cache depends on the mutation
/// side clearing the SAME instance (see `from_pool_with_cache`), and a
/// silently-enabled private cache in embedder/tooling code would serve
/// stale results after any out-of-band mutation.
pub const DEFAULT_SQL_CACHE_BYTES: usize = 256 * 1024 * 1024;

/// Default per-read safety cap (rows).  Matches `DEFAULT_PROBE_CAP` in askld so
/// probe and read agree on what "too big" means; see `EphContext::read_cap`.
pub const DEFAULT_READ_CAP: usize = 1000;

/// Spacing between consecutive DFS numbers, and therefore the room every
/// instance must leave between its own `dfs_enter` and `dfs_exit`.
///
/// This is free: each instance consumes a stride as it is numbered.  Query-time
/// rows are numbered into that gap (see `insert_instance_level`), so an instance
/// narrower than a stride cannot hold its own search matches — they land past
/// its `dfs_exit` and silently stop being its descendants, because containment
/// only ever reads the child's `dfs_enter`.
///
/// Stated as a producer law rather than as the ephemeral geometry's arithmetic:
/// the previous constant was `2 + 127 * 8 = 1018`, a derived number that read
/// like a bound and tied the upload contract to a runtime tuning choice.  The
/// upload validator enforces this one so a new indexer cannot quietly lose it.
pub const DFS_STRIDE: i64 = 1024;

// ============================================================================
// Ephemeral layer batch types
// ============================================================================

pub struct EphSymbolRow {
    pub name: String,
    pub path: String,
    pub project_id: i32,
    pub symbol_type: i32,
    pub scope: Option<i32>,
    pub leaf_name: String,
}

pub struct EphInstanceRow {
    pub symbol_id: i64,
    pub object_id: i32,
    pub start: i64,
    pub end: i64,
    pub instance_type: i32,
}

pub struct EphRefRow {
    pub to_symbol: i64,
    pub from_object: i32,
    pub start: i64,
    pub end: i64,
}

/// Narrow each i64 offset to i32 for the `int4range` column, failing loudly
/// on overflow rather than silently truncating.
fn try_offsets<I: Iterator<Item = i64>>(iter: I, kind: &'static str) -> Result<Vec<i32>> {
    iter.map(|off| {
        i32::try_from(off).map_err(|_| anyhow::anyhow!("{} offset {} exceeds i32 range", kind, off))
    })
    .collect()
}

/// Rewrite a Diesel error from a batch insert into a user-facing message when
/// it's a foreign-key violation.  The bare Diesel/Postgres message is
/// adequate for operators but useless to a query author who needs to know
/// *which input field* in their `ephemeral_*(...)` verb pointed at a
/// non-existent row.
///
/// `default_prefix` is used both as the fallback message prefix and (lower-
/// cased without "Failed to batch insert eph " noise) to label the verb that
/// triggered the insert.
fn explain_eph_insert_err(
    default_prefix: &'static str,
    err: diesel::result::Error,
) -> anyhow::Error {
    use diesel::result::{DatabaseErrorKind, Error as E};
    if let E::DatabaseError(DatabaseErrorKind::ForeignKeyViolation, info) = &err {
        let constraint = info.constraint_name().unwrap_or("");
        // Constraint names come in two generations: the historical ones
        // (Postgres RENAME preserves constraint names, so live DBs keep the
        // eph_layer-era names) and the ones a regenerated/squashed schema
        // would auto-derive from the current column names.  Match both so
        // the diagnostics survive a future baseline regeneration.
        let field = match constraint {
            "symbol_instances_symbol_fkey" => Some(("ephemeral_instance", "symbol_id")),
            "symbol_instances_object_id_fkey" => Some(("ephemeral_instance", "object_id")),
            "symbol_instances_eph_layer_fkey" | "symbol_instances_layer_fkey" => {
                Some(("ephemeral_instance", "layer"))
            }
            "symbol_refs_to_symbol_fkey" => Some(("ephemeral_ref", "to_symbol")),
            "symbol_refs_eph_layer_fkey" | "symbol_refs_layer_fkey" => {
                Some(("ephemeral_ref", "layer"))
            }
            "symbols_eph_layer_fkey" | "symbols_layer_fkey" => Some(("ephemeral_symbol", "layer")),
            _ => None,
        };
        if let Some((verb, fname)) = field {
            return anyhow::anyhow!(
                "{}: '{}' refers to a row that does not exist \
                 (or is in a different layer than this insert can see). \
                 Postgres constraint: {}",
                verb,
                fname,
                constraint
            );
        }
    }
    anyhow::anyhow!("{}: {}", default_prefix, err)
}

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

/// Batch of ephemeral rows to insert into a single layer.
pub struct LayerBatch {
    pub symbols: Vec<EphSymbolRow>,
    pub instances: Vec<EphInstanceRow>,
    pub refs: Vec<EphRefRow>,
}

impl LayerBatch {
    pub fn new() -> Self {
        Self {
            symbols: Vec::new(),
            instances: Vec::new(),
            refs: Vec::new(),
        }
    }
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

/// What every pooled session is told when it opens: the idle-in-transaction
/// backstop and the plan cache mode.  Every `custom_setup` calls this -- a
/// replaced `custom_setup` does not compose with the one it replaces, and
/// the settings were once repeated by hand at each site.
pub async fn setup_pool_session(
    conn: &mut AsyncPgConnection,
) -> std::result::Result<(), diesel::ConnectionError> {
    use diesel_async::SimpleAsyncConnection;
    conn.batch_execute(&format!(
        "SET idle_in_transaction_session_timeout = '{EPH_POOL_IDLE_IN_TXN_TIMEOUT}'; \
         SET plan_cache_mode = {POOL_PLAN_CACHE_MODE}"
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
    /// SQL trace and nowhere else (see `sql_trace::ReadLimit`).
    pub async fn cached_load_limited<Q, T>(
        &self,
        limit: i64,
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
        limit: Option<i64>,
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
    /// - `chain_dependent = true` (the filter tree contains subquery-level
    ///   chain dependence, [`CompositeFilter::is_chain_dependent`]): the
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
        limit: Option<i64>,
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

    /// Map object ids to their owning projects.  Used by `layer { … }`
    /// validation to reject references the scoped inserts would otherwise
    /// silently drop (the per-root insert SQL filters rows by project, so a
    /// typo'd object id would commit hollow, input-keyed — i.e. sticky —
    /// cache layers with no diagnostic).
    pub async fn load_object_projects(
        &self,
        object_ids: &[i32],
    ) -> Result<std::collections::HashMap<i32, i32>> {
        use crate::schema_diesel::objects;

        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let rows: Vec<(i32, i32)> = objects::table
            .filter(objects::id.eq_any(object_ids))
            .select((objects::id, objects::project_id))
            .traced(SqlPath::DirectLoad)
            .load(&mut *connection)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to load object projects: {}", e))?;

        Ok(rows.into_iter().collect())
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
    pub const TEST_INPUT_RECURSIVE_MULTI_INSTANCE: &'static str =
        "test_input_recursive_multi_instance.sql";
    pub const TEST_INPUT_MANY_REFS_ONE_TARGET: &'static str = "test_input_many_refs_one_target.sql";
    pub const VERB_TEST: &'static str = "verb_test.sql";
    pub const TEST_INPUT_SEARCH: &'static str = "test_input_search.sql";
    pub const TEST_INPUT_ONE_NAME_TWO_PROGRAMS: &'static str =
        "test_input_one_name_two_programs.sql";

    /// Lookup table of test-fixture file name → embedded SQL.  Kept here so
    /// each new fixture only needs to land its file under `askl/sql/` and add
    /// one line to this list (vs. an `include_str!` arm per fixture).
    const TEST_FIXTURES: &'static [(&'static str, &'static str)] = &[
        (
            "test_input_a.sql",
            include_str!("../../../sql/test_input_a.sql"),
        ),
        (
            "test_input_b.sql",
            include_str!("../../../sql/test_input_b.sql"),
        ),
        (
            "test_input_modules.sql",
            include_str!("../../../sql/test_input_modules.sql"),
        ),
        (
            "test_input_symbol_tokens.sql",
            include_str!("../../../sql/test_input_symbol_tokens.sql"),
        ),
        ("verb_test.sql", include_str!("../../../sql/verb_test.sql")),
        (
            "test_input_containment.sql",
            include_str!("../../../sql/test_input_containment.sql"),
        ),
        (
            "test_input_tree_browser.sql",
            include_str!("../../../sql/test_input_tree_browser.sql"),
        ),
        (
            "test_input_nested_func.sql",
            include_str!("../../../sql/test_input_nested_func.sql"),
        ),
        (
            "test_input_struct_fields.sql",
            include_str!("../../../sql/test_input_struct_fields.sql"),
        ),
        (
            "test_input_name_in_many_structs.sql",
            include_str!("../../../sql/test_input_name_in_many_structs.sql"),
        ),
        (
            "test_input_many_occurrences_few_pairs.sql",
            include_str!("../../../sql/test_input_many_occurrences_few_pairs.sql"),
        ),
        (
            "test_input_escalation.sql",
            include_str!("../../../sql/test_input_escalation.sql"),
        ),
        (
            "test_input_ref_identity.sql",
            include_str!("../../../sql/test_input_ref_identity.sql"),
        ),
        (
            "test_input_hidden_children.sql",
            include_str!("../../../sql/test_input_hidden_children.sql"),
        ),
        (
            "test_input_one_name_many_files.sql",
            include_str!("../../../sql/test_input_one_name_many_files.sql"),
        ),
        (
            "test_input_recursive_multi_instance.sql",
            include_str!("../../../sql/test_input_recursive_multi_instance.sql"),
        ),
        (
            "test_input_many_refs_one_target.sql",
            include_str!("../../../sql/test_input_many_refs_one_target.sql"),
        ),
        (
            "test_input_type_filter.sql",
            include_str!("../../../sql/test_input_type_filter.sql"),
        ),
        (
            "test_input_reference_roles.sql",
            include_str!("../../../sql/test_input_reference_roles.sql"),
        ),
        (
            "test_input_witness.sql",
            include_str!("../../../sql/test_input_witness.sql"),
        ),
        (
            "test_input_relation_rows.sql",
            include_str!("../../../sql/test_input_relation_rows.sql"),
        ),
        (
            "test_input_role_words.sql",
            include_str!("../../../sql/test_input_role_words.sql"),
        ),
        (
            "test_input_search.sql",
            include_str!("../../../sql/test_input_search.sql"),
        ),
        (
            "test_input_one_name_two_programs.sql",
            include_str!("../../../sql/test_input_one_name_two_programs.sql"),
        ),
    ];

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

        let sql_query = diesel::sql_query(sql)
            .bind::<Text, _>(query.to_string())
            .bind::<Array<Integer>, _>(project_ids.to_vec())
            .bind::<Array<BigInt>, _>(visible_ids.to_vec())
            .bind::<Integer, _>(limit as i32);

        let rows: std::sync::Arc<Vec<NameSuggestionRow>> =
            self.cached_load_limited(limit as i64, sql_query).await?;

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
        let result: Option<Vec<u8>> = diesel::sql_query(
            r#"
            SELECT COALESCE(oc.content, cs.content) AS content
            FROM index.objects o
            LEFT JOIN index.object_contents oc ON oc.object_id = o.id
            LEFT JOIN index.content_store cs ON cs.content_hash = o.content_hash
            WHERE o.id = $1
              AND o.id > 0
            "#,
        )
        .bind::<diesel::sql_types::Integer, _>(object_id)
        .traced(SqlPath::DirectLoad)
        .get_result::<ContentRow>(&mut *connection)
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
        filter: &CompositeFilter,
        eph: &EphContext,
    ) -> Result<bool> {
        let chain_dependent = filter.is_chain_dependent();
        let rows: Vec<(Symbol, SymbolInstance, Object, Project)> = self
            .cached_load_partitioned(eph, chain_dependent, None, |vis| {
                let mut q = build_current_query(vis);
                if let Some(expr) = filter.compose_current(vis) {
                    q = q.filter(expr);
                }
                q.filter(vis.guard()).limit(1)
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
        filter: &CompositeFilter,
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
        filter: &CompositeFilter,
        eph: &EphContext,
    ) -> Result<Vec<MatchedInstance>> {
        let chain_dependent = filter.is_chain_dependent();
        let read_limit: i64 = match eph.read_cap() {
            0 => i64::MAX,
            c => c as i64 + 1,
        };
        let rows: Vec<(Symbol, SymbolInstance, Object, Project)> = self
            .cached_load_partitioned(eph, chain_dependent, Some(read_limit), |vis| {
                let mut q = build_current_query(vis);
                if let Some(expr) = filter.compose_current(vis) {
                    q = q.filter(expr);
                }
                q.filter(vis.guard()).limit(read_limit)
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
    /// Observed at ingest and stored with the project (migration
    /// `2026-11-22-000002`), so asking costs one small cached read and no
    /// look at the references.  The cache is cleared by every upload, as it
    /// is for anything else an upload changes.
    pub async fn what_projects_state(&self) -> Result<Vec<ProjectStates>> {
        use crate::schema_diesel::projects;

        let rows: std::sync::Arc<Vec<(i32, String, bool, bool, bool)>> = self
            .cached_load(projects::table.order(projects::id.asc()).select((
                projects::id,
                projects::project_name,
                projects::states_roles,
                projects::has_declares,
                projects::has_holds,
            )))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to read what the indices state: {}", e))?;
        Ok(rows
            .iter()
            .map(
                |(project, name, states_roles, has_declares, has_holds)| ProjectStates {
                    project: *project,
                    name: name.clone(),
                    states_roles: *states_roles,
                    has_declares: *has_declares,
                    has_holds: *has_holds,
                },
            )
            .collect())
    }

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

    /// Query child instance IDs directly from DB given parent instance IDs.
    ///
    /// `within` is what a probe already found for the statement being derived
    /// (see `ExecutionContext::probe_resolved`): every instance the statement
    /// can have, at most the cap of them.  The derive then answers "which of
    /// THESE do the parents hold or refer to", in SQL, so it is bounded by
    /// what the statement is and not by what one neighbour reaches.  `None`
    /// when no probe resolved the statement: the read is the neighbour's
    /// whole side, under the limit.
    ///
    /// `edge` is the edge being derived along: containment if it accepts it,
    /// and the references that pass its test.
    pub async fn find_child_instance_ids(
        &self,
        parent_ids: &[i64],
        edge: Edge,
        filter: &CompositeFilter,
        within: Option<&[i64]>,
        eph: &EphContext,
    ) -> Result<(Vec<crate::symbols::SymbolInstanceId>, bool)> {
        let within: Option<InstanceSet> = within.map(canonical_instance_set);
        // Canonical binds: callers pass selection-order ids; the SQL cache
        // keys on rendered binds, so sort+dedup for run-stable keys.
        let mut canonical: Vec<i64> = parent_ids.to_vec();
        canonical.sort_unstable();
        canonical.dedup();
        let parent_ids: &[i64] = &canonical;

        let visible_ids = eph.visible_ids();
        let eph_ids: &[i64] = &visible_ids;
        let chain_dependent = filter.is_chain_dependent();

        // Canonical bind order for cache-key stability (see find_edges_between).
        let mut source_ids = parent_ids.to_vec();
        source_ids.sort_unstable();
        source_ids.dedup();

        // `read_cap == 0` disables the safety cap (matches probe cap 0 and
        // ResultBudget 0 = unlimited); `i64::MAX` keeps every `.limit()` call
        // uniform while never truncating.
        let read_limit: i64 = match eph.read_cap() {
            0 => i64::MAX,
            c => c as i64 + 1,
        };
        let mut all_ids: Vec<i64> = Vec::new();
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
            let has_children_filtered =
                filter.constrains_has_children() || filter.constrains_derive_has_children();
            let results: Vec<(Symbol, SymbolInstance, Symbol, SymbolInstance, Object)> =
                if has_children_filtered {
                    self.cached_load_partitioned(eph, chain_dependent, Some(read_limit), |vis| {
                        let mut q =
                            build_has_children_query(&InstanceSet::Ids(source_ids.clone()), vis);
                        if let Some(expr) = filter.compose_has_children(vis) {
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
                        q.filter(vis.guard()).limit(read_limit)
                    })
                    .await
                    .map_err(|e| anyhow::anyhow!("Failed to find has-child instance IDs: {}", e))?
                } else {
                    // Fast path: CTE-materialised source set (planner-hint fix).
                    self.cached_load_partitioned(eph, chain_dependent, Some(read_limit), |vis| {
                        let candidates = has_children_candidates(source_ids.clone(), vis);
                        let mut children = build_has_children_query(
                            &InstanceSet::Of(candidates.name().clone()),
                            vis,
                        );
                        if let Some(within) = &within {
                            children = children.filter(within.holds("contained_instances.id"));
                        }
                        With::new(
                            vec![candidates],
                            children.filter(vis.guard()).limit(read_limit),
                        )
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
            derive_capped |= results.len() as i64 >= read_limit;
            all_ids.extend(results.iter().map(|(_, _, _, child_inst, _)| child_inst.id));
        }

        if let Some(test) = edge.refs() {
            use super::cte::PROBE_OVERFLOW;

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
            // there: the two steps consult chain-visible rows.
            let vis = EphVisibility::combined(eph);
            let mut references =
                build_children_query(&InstanceSet::Ids(source_ids.clone()), test, &vis);
            if let Some(expr) = filter.compose_children(&vis) {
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
                    With::new(vec![referenced], instances.limit(read_limit))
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
            derive_capped |= overflowed || results.len() as i64 >= read_limit;
            all_ids.extend(results.iter().copied().filter(|id| *id != PROBE_OVERFLOW));
        }

        all_ids.sort_unstable();
        all_ids.dedup();
        Ok((
            all_ids
                .into_iter()
                .map(crate::symbols::SymbolInstanceId::new)
                .collect(),
            derive_capped,
        ))
    }

    /// Query parent instance IDs directly from DB given child instance IDs.
    pub async fn find_parent_instance_ids(
        &self,
        child_ids: &[i64],
        edge: Edge,
        filter: &CompositeFilter,
        within: Option<&[i64]>,
        eph: &EphContext,
    ) -> Result<(Vec<crate::symbols::SymbolInstanceId>, bool)> {
        // See `find_child_instance_ids`: what a probe found for the statement
        // being derived, when one did.
        let within: Option<InstanceSet> = within.map(canonical_instance_set);
        // Canonical binds: callers pass selection-order ids; the SQL cache
        // keys on rendered binds, so sort+dedup for run-stable keys.
        let mut canonical: Vec<i64> = child_ids.to_vec();
        canonical.sort_unstable();
        canonical.dedup();
        let child_ids: &[i64] = &canonical;

        let visible_ids = eph.visible_ids();
        let eph_ids: &[i64] = &visible_ids;
        let chain_dependent = filter.is_chain_dependent();

        // Canonical bind order for cache-key stability (see find_edges_between).
        let mut source_ids = child_ids.to_vec();
        source_ids.sort_unstable();
        source_ids.dedup();

        // `read_cap == 0` disables the safety cap (matches probe cap 0 and
        // ResultBudget 0 = unlimited); `i64::MAX` keeps every `.limit()` call
        // uniform while never truncating.
        let read_limit: i64 = match eph.read_cap() {
            0 => i64::MAX,
            c => c as i64 + 1,
        };
        let mut all_ids: Vec<i64> = Vec::new();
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
                .cached_load_partitioned(eph, chain_dependent, Some(read_limit), |vis| {
                    let mut q = build_parents_query(source_ids.clone(), test, vis);
                    if let Some(expr) = filter.compose_parents(vis) {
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
                    q.filter(vis.guard()).limit(read_limit)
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
            derive_capped |= results.len() as i64 >= read_limit;
            all_ids.extend(results.iter().map(|(_, parent_inst)| parent_inst.id));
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
                .cached_load_partitioned(eph, chain_dependent, Some(read_limit), |vis| {
                    let mut q = build_has_parents_query(source_ids.clone(), vis);
                    if let Some(expr) = filter.compose_has_parents(vis) {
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
                    q.filter(vis.guard()).limit(read_limit)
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
            derive_capped |= results.len() as i64 >= read_limit;
            all_ids.extend(
                results
                    .iter()
                    .map(|(_, _, _, container_inst)| container_inst.id),
            );
        }

        all_ids.sort_unstable();
        all_ids.dedup();
        Ok((
            all_ids
                .into_iter()
                .map(crate::symbols::SymbolInstanceId::new)
                .collect(),
            derive_capped,
        ))
    }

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
        let edge_limit: Option<i64> = (edge_cap > 0).then(|| edge_cap as i64 + 1);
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
                        edge_limit,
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
        if edge_cap > 0 {
            let mut kept: Vec<ImplicitEdge> = Vec::with_capacity(results.len());
            let mut i = 0;
            while i < results.len() {
                let from = results[i].from_instance_id;
                let mut j = i;
                while j < results.len() && results[j].from_instance_id == from {
                    j += 1;
                }
                if j - i > edge_cap {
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

    // ========================================================================
    // Ephemeral layer CRUD
    // ========================================================================

    /// Begin a transactional ephemeral layer create-or-find.
    ///
    /// Opens a database transaction and performs an atomic upsert on `layers`.
    /// Returns an `EphTransaction` that holds the connection with an open transaction.
    /// Most callers should use [`Index::with_eph_layer`] instead, which owns
    /// commit/rollback and the 2-phase `populated` flip through a scoped closure.
    ///
    /// The `created` flag uses PostgreSQL's `xmax = 0` trick: a freshly inserted row
    /// has xmax=0, while an ON CONFLICT UPDATE sets xmax to the updating transaction.
    ///
    /// ## Implicit serialization between concurrent creators
    ///
    /// Two requests with the same `hash` that race for the layer will both
    /// reach the `INSERT … ON CONFLICT` statement; the loser blocks on a
    /// row-level lock until the winner's transaction commits or rolls back.
    /// The winner inserts with `populated = FALSE`, runs the populate batch,
    /// flips `populated = TRUE`, and commits — all in one transaction.  The
    /// loser unblocks after the commit and sees `created = false, populated
    /// = true`.  A `created = false, populated = false` cache hit is an
    /// anomaly (someone committed the layer row without running the populate
    /// batch — e.g. a future writer that bypasses [`Index::with_eph_layer`]);
    /// it surfaces as an error rather than a silently-half-built layer.
    ///
    /// ## `parent_id` semantics under cache collision
    ///
    /// `parent_id` is recorded only when the row is *first* inserted; the
    /// `ON CONFLICT DO UPDATE` clause only touches `last_used`.  Under
    /// per-root materialisation this is vacuous rather than a caveat: a
    /// layer's parent is a pure function of its hash (a root shard's hash
    /// folds its root's identity and its parent IS that root; a selection
    /// shard's hash folds its parent id), so a cache hit always carries the
    /// same `parent_id` the caller would have written.
    pub async fn create_eph_layer(
        &self,
        parent_id: Option<i64>,
        root_shard_id: Option<i64>,
        hash: &[u8],
        kind: EphLayerKind,
    ) -> Result<EphTransaction<'_>> {
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        diesel::sql_query("BEGIN")
            .traced(SqlPath::LayerPopulate)
            .execute(&mut *conn)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to BEGIN transaction: {}", e))?;

        // Diesel-DSL upsert: VALUES + ON CONFLICT (hash) DO UPDATE SET
        // last_used = now() RETURNING (id, xmax = 0 AS created, populated, truncated).
        // The `xmax = 0` projection is PG-specific (works because a
        // freshly-inserted row has xmax = 0 while an ON CONFLICT DO
        // UPDATE bumps xmax to the updating txid) — express it via a
        // `sql::<Bool>` fragment.
        //
        // `truncated` is reset to FALSE on insert (a fresh layer has not
        // truncated anything yet); on cache hit we read the value previously
        // written by the layer's original creator so the caller can re-emit
        // the same warning.
        use crate::schema_diesel::layers;
        use diesel::sql_types::Bool;
        let upsert_result = diesel::insert_into(layers::table)
            .values((
                layers::parent_id.eq(parent_id),
                layers::root_shard_id.eq(root_shard_id),
                layers::hash.eq(hash),
                layers::kind.eq(kind.as_str()),
                layers::populated.eq(false),
                layers::truncated.eq(false),
            ))
            .on_conflict(layers::hash)
            .do_update()
            .set(layers::last_used.eq(diesel::dsl::now))
            .returning((
                layers::id,
                diesel::dsl::sql::<Bool>("xmax = 0"),
                layers::populated,
                layers::truncated,
            ))
            .traced(SqlPath::LayerPopulate)
            .get_result::<(i64, bool, bool, bool)>(&mut *conn)
            .await;
        let (id, created, populated, truncated_on_open) = match upsert_result {
            Ok(row) => row,
            Err(e) => {
                let _ = diesel::sql_query("ROLLBACK")
                    .traced(SqlPath::LayerPopulate)
                    .execute(&mut *conn)
                    .await;
                // A parent/root-shard FK violation here means the referenced
                // layer was purged between this statement's earlier
                // materialization steps and this insert (e.g. `purge_eph_cache`
                // won the layers lock in the gap between a root shard's commit
                // and its selection shard).  The cache is coherent — this
                // request just
                // straddled the purge — so tell the user to retry rather
                // than surfacing a raw constraint error.
                use diesel::result::{DatabaseErrorKind, Error as E};
                if let E::DatabaseError(DatabaseErrorKind::ForeignKeyViolation, info) = &e {
                    let constraint = info.constraint_name().unwrap_or("");
                    // Both constraint-name generations: historical
                    // (eph_layers_*, preserved by RENAME on live DBs) and
                    // regenerated-baseline (layers_*).
                    if constraint.starts_with("eph_layers_") || constraint.starts_with("layers_") {
                        anyhow::bail!(
                            "ephemeral cache was purged while this statement was \
                             executing (index update or project deletion); \
                             please retry the query"
                        );
                    }
                }
                return Err(anyhow::anyhow!("Failed to upsert eph layer: {}", e));
            }
        };

        // 2-PC sanity check: cache hits must be populated.  A
        // `created=false, populated=false` row means a previous writer
        // committed the layer without running the populate batch — an
        // invariant violation we'd rather see than silently feed callers
        // half-built state.
        if !created && !populated {
            let _ = diesel::sql_query("ROLLBACK")
                .traced(SqlPath::LayerPopulate)
                .execute(&mut *conn)
                .await;
            anyhow::bail!(
                "layers row id={} found with populated=false on cache hit; \
                 a previous writer committed without running the populate batch \
                 (this would silently return wrong results — see Index::with_eph_layer)",
                id,
            );
        }

        Ok(EphTransaction {
            conn,
            layer_id: id,
            created,
            truncated_on_open,
            finished: false,
        })
    }

    /// Run `body` inside an ephemeral-layer transaction, committing on success
    /// and rolling back on error.  This is the safe entry point: the
    /// `EphTransaction` cannot escape the closure, so a future cancellation
    /// or `?` early-return cannot leave a dangling open transaction.
    ///
    /// Returns `(layer_id, created, body_result)`.
    ///
    /// ## Implicit serialization between concurrent creators
    ///
    /// The contract documented on [`Index::create_eph_layer`] applies: the
    /// loser of a hash race blocks on the row lock until the winner
    /// commits, so populating-and-committing inside `body` is what keeps
    /// concurrent readers from seeing an empty layer.
    ///
    /// ## Cancellation
    ///
    /// If the outer future returned by `with_eph_layer` is dropped before
    /// either branch of the match resolves, the open transaction goes back
    /// into the bb8 pool with `EphTransaction.finished = false`.
    /// [`EphTransaction::Drop`] is synchronous and only logs at error level
    /// — it does **not** issue `ROLLBACK`. Cleanup happens at the *next*
    /// checkout of that connection via
    /// `RecyclingMethod::CustomQuery("ROLLBACK")` (configured in
    /// [`Index::connect`]).  In other words, the cancellation safety of
    /// this API depends on the pool recycling configuration; do not change
    /// `RecyclingMethod` without revisiting this contract.
    pub async fn with_eph_layer<'s, F>(
        &'s self,
        parent_id: Option<i64>,
        root_shard_id: Option<i64>,
        hash: &[u8],
        kind: EphLayerKind,
        body: F,
    ) -> Result<LayerOutcome>
    where
        F: for<'b> FnOnce(&'b mut EphTransaction<'s>) -> EphScopedFut<'b, bool>,
    {
        let mut txn = self
            .create_eph_layer(parent_id, root_shard_id, hash, kind)
            .await?;
        let layer_id = txn.layer_id();
        let created = txn.created();

        // Cache hit: skip the populate callback entirely and propagate the
        // `truncated` flag that the original creator already wrote.  Doing
        // this here (rather than expecting every caller to check `created`)
        // keeps the body closure single-shape and ensures cached truncation
        // warnings always surface to the caller.
        if !created {
            let truncated = txn.truncated_on_open();
            txn.commit().await?;
            return Ok(LayerOutcome {
                layer_id,
                created: false,
                truncated,
            });
        }

        match super::sql_trace::in_layer_populate(body(&mut txn)).await {
            Ok(truncated) => {
                // 2-PC: record `truncated` and `populated` in the same
                // transaction as the populate batch so the flag and the rows
                // commit atomically.
                txn.mark_truncated(truncated).await?;
                txn.mark_populated().await?;
                txn.commit().await?;
                Ok(LayerOutcome {
                    layer_id,
                    created: true,
                    truncated,
                })
            }
            Err(e) => {
                let _ = txn.rollback().await;
                Err(e)
            }
        }
    }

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
        let rows = objects::table
            .filter(objects::layer.eq_any(visible))
            .filter(objects::layer.lt(0))
            .select((objects::project_id, objects::layer))
            .distinct()
            .order((objects::project_id.asc(), objects::layer.asc()))
            .traced(SqlPath::DirectLoad)
            .load::<(i32, i64)>(&mut *connection)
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

        let ids = symbol_instances::table
            .filter(symbol_instances::layer.eq_any(layer_ids))
            .select(symbol_instances::id)
            .traced(SqlPath::DirectLoad)
            .load::<i64>(&mut *connection)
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

        diesel::update(layers::table.filter(layers::id.eq_any(layer_ids)).filter(
            diesel::dsl::sql::<Bool>("last_used < now() - interval '1 hour'"),
        ))
        .set(layers::last_used.eq(diesel::dsl::now))
        .traced(SqlPath::DirectLoad)
        .execute(&mut *connection)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to touch eph layers: {}", e))?;

        Ok(())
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

        let results = query
            .traced(SqlPath::DirectLoad)
            .load::<(i32, i32)>(&mut *connection)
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
            .limit(RESOLVE_SOURCE_FILE_LIMIT)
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
const RESOLVE_SOURCE_FILE_LIMIT: i64 = 50;

/// Helper for `RETURNING id` on BigInt columns.
#[derive(diesel::QueryableByName)]
struct IdRow {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    id: i64,
}

/// One byte-range match produced by [`Index::search_content_matches`].
#[derive(diesel::QueryableByName, Debug, Clone, PartialEq, Eq)]
pub struct SearchMatchRow {
    #[diesel(sql_type = diesel::sql_types::Integer)]
    pub object_id: i32,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    pub project_id: i32,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    pub start_byte: i32,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    pub end_byte: i32,
}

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

/// LIKE-escape a raw user query and wrap with the surrounding wildcards.  The
/// three LIKE metacharacters (`\`, `%`, `_`) are escaped with a backslash so
/// they match literally in the pre-filter.  Without this, a query like
/// `"mana_ib_reg_user_"` would have each `_` treated as a single-character
/// wildcard, ballooning the pg_trgm recheck candidate set by an order of
/// magnitude — see the EXPLAIN ANALYZE numbers in the plan.
fn make_like_pattern(query: &str) -> String {
    format!("%{}%", super::mixins::escape_like(query))
}

/// Build one of the four search SQL variants.  Each variant uses the same
/// `content_store ⋈ objects ⋈ LATERAL find_substr_byte_ranges(...)` skeleton
/// and differs only in three places — what gets passed to the helper
/// (lowercased haystack/needle vs raw), the pre-filter predicate the GIN
/// indexes can hit, and whether a whole-word boundary check is appended.
///
/// Bind slots:
///   $1 = needle (raw query, used by `find_substr_byte_ranges`'s `position()`)
///   $2 = limit + 1
///   $3 = either `make_like_pattern(query)` (variants 1, 2, 4) OR `visible_project_ids`
///        (variant 3 with project filter) — depends on `uses_like_pattern`
///   $4 = `visible_project_ids` (only when variant uses LIKE AND project filter is present)
///
/// When a project filter is present, the search query adds
/// `AND o.project_id = ANY($N)` on the objects join.  Content shared
/// across projects (same content_hash, different project_id on the
/// referring objects) is naturally scoped: each project's object comes
/// through the same objects JOIN and the ANY() filter keeps only the
/// caller's project's entries.
///
/// PostgreSQL 16 rejects prepared statements with unreferenced parameters
/// ("wrong number of parameters"), so the bind chain — and therefore the
/// project-filter slot — must match exactly which params the SQL uses.
fn build_search_sql(
    whole_word: bool,
    case_sensitive: bool,
    eph_branch: bool,
    scope: Option<&[(i32, i32, i32)]>,
) -> String {
    let uses_like_pattern = !(whole_word && !case_sensitive);

    // Haystack/needle passed to find_substr_byte_ranges.
    let (haystack_expr, needle_expr) = if case_sensitive {
        ("cs.content_text", "$1")
    } else {
        ("lower(cs.content_text)", "lower($1)")
    };

    // Index-hitting pre-filter.  Variants 1/2/4 reference the pre-escaped
    // LIKE pattern bound as $3 (see make_like_pattern above).
    let pre_filter = match (whole_word, case_sensitive) {
        (false, false) => "cs.content_text ILIKE $3",
        (false, true) => "cs.content_text LIKE $3",
        (true, false) => "cs.content_tsv @@ phraseto_tsquery('simple', lower($1))",
        (true, true) => "cs.content_text LIKE $3",
    };

    // Whole-word boundary check appended to WHERE (variants 3 and 4 only).
    // Uses p.start_char against the *original* content_text — `is_word_char`
    // only inspects ASCII ranges so original case is fine.
    let boundary_clauses = if whole_word {
        " AND (p.start_char = 1 \
                OR NOT index.is_word_char(substring(cs.content_text from p.start_char - 1 for 1))) \
           AND (p.start_char + char_length($1) > char_length(cs.content_text) \
                OR NOT index.is_word_char(substring(cs.content_text from p.start_char + char_length($1) for 1)))"
    } else {
        ""
    };

    // Project-level scoping: ALWAYS present.  Per-root populate scopes
    // every search to one project; the caller intersects the composite
    // filter's resolved project set with the root's project and binds the
    // result (possibly empty — zero rows, the uniform empty shard).  Content
    // shared across projects is naturally scoped: for each cs row the JOIN
    // produces one object per project that references it, and
    // `o.project_id = ANY($N)` keeps only the caller's.  Slot shifts based
    // on whether $3 holds the LIKE pattern.
    let (proj_slot, layer_slot) = if uses_like_pattern {
        ("$4", "$5")
    } else {
        ("$3", "$4")
    };
    let project_filter = format!(" AND o.project_id = ANY({proj_slot})");
    let layer_filter = format!(
        " AND o.layer = ANY({layer_slot}){}",
        if eph_branch { " AND o.layer < 0" } else { "" }
    );
    // Container scope-fusion.  The resolved (object, [lo,hi)) ranges are inlined
    // as literals (trusted DB integers, never user text) so the object-level
    // `o.id IN (...)` is a plain top-level predicate the planner pushes BEFORE
    // the LATERAL — pruning `find_substr_byte_ranges` to the container's objects
    // (the actual speedup).  The `EXISTS (VALUES …)` then refines to the byte
    // range for a finer container (a `func` body); for a whole-object container
    // (`file`/`dir`) it is trivially satisfied.  `None` => unscoped (no clause);
    // an empty scope => the container matched nothing => `AND FALSE`.
    let scope_filter = match scope {
        None => String::new(),
        Some(ranges) if ranges.is_empty() => " AND FALSE".to_string(),
        Some(ranges) => {
            let mut oids: Vec<i32> = ranges.iter().map(|r| r.0).collect();
            oids.sort_unstable();
            oids.dedup();
            let oid_list = oids
                .iter()
                .map(|o| o.to_string())
                .collect::<Vec<_>>()
                .join(",");
            let values = ranges
                .iter()
                .map(|(o, lo, hi)| format!("({o},{lo},{hi})"))
                .collect::<Vec<_>>()
                .join(",");
            format!(
                " AND o.id IN ({oid_list}) \
                 AND EXISTS (SELECT 1 FROM (VALUES {values}) AS c(oid, lo, hi) \
                     WHERE c.oid = o.id AND p.start_byte >= c.lo AND p.start_byte < c.hi)"
            )
        }
    };

    // No ORDER BY: with a bare `LIMIT $2` Postgres can stop the LATERAL recheck
    // as soon as limit+1 matches exist, instead of ranking every GIN candidate
    // before truncating.  Truncation is therefore non-deterministic in *which*
    // matches drop (the count and the `truncated` flag are unaffected) — an
    // accepted trade-off for the dense-common-term case.  Re-sort the ≤limit set
    // in Rust if a stable display order is ever needed.
    format!(
        "SELECT \
            o.id AS object_id, \
            o.project_id, \
            p.start_byte, \
            p.end_byte \
         FROM index.content_store cs \
         JOIN index.objects o ON o.content_hash = cs.content_hash \
         CROSS JOIN LATERAL index.find_substr_byte_ranges({haystack}, {needle}, $2) AS p \
         WHERE {pre_filter}{project_filter}{layer_filter}{scope_filter}{boundary} \
         LIMIT $2",
        haystack = haystack_expr,
        needle = needle_expr,
        pre_filter = pre_filter,
        project_filter = project_filter,
        layer_filter = layer_filter,
        scope_filter = scope_filter,
        boundary = boundary_clauses,
    )
}

impl Index {
    /// Find every byte-range occurrence of `query` in the content of indexed
    /// objects, subject to the surrounding command's `composite_filter`.
    ///
    /// The candidate query joins `content_store` to `objects` directly so
    /// files without indexed symbols (docs, configs, headers) are reachable.
    /// `composite_filter.compose_objects()` is materialised as a `Vec<i32>`
    /// of visible object_ids and bound into the SQL; selectors that don't
    /// constrain objects (most filters) yield no extra clause.
    ///
    /// Returns at most `limit` matches.  The fence is enforced via SQL
    /// `LIMIT N+1`: if more than `limit` rows came back, the (limit+1)th is
    /// dropped and `truncated = true` is returned so the caller can persist
    /// the flag on the layer and surface the warning.
    ///
    /// Takes a caller-supplied connection: the only caller is search's
    /// deferred populate closure, which runs inside an [`EphTransaction`]
    /// and must not check out a second pool connection while the layer's
    /// row lock is held (a pool-exhaustion deadlock under concurrent
    /// searches).
    pub async fn search_content_matches_on(
        connection: &mut AsyncPgConnection,
        query: &str,
        case_sensitive: bool,
        whole_word: bool,
        composite_filter: &CompositeFilter,
        limit: usize,
        project_id: i32,
        visible_layers: &[i64],
        eph_branch: bool,
        scope: Option<&[(i32, i32, i32)]>,
    ) -> Result<(Vec<SearchMatchRow>, bool)> {
        use crate::schema_diesel::objects;
        use diesel::sql_types::{Array, BigInt, Integer, Text};

        // SATURATING, not `as i32`: the bind is a 32-bit Integer, and a
        // truncating cast turns a too-large cap into a small or negative one
        // (`limit=2^32` truncated to 0; `limit=2^31` bound a negative LIMIT).
        // A cap the bind cannot express means "no effective cap".
        // `SearchSelector` clamps to `i32::MAX` before the value ever gets
        // here, so this is the guard for other callers, not the live fix.
        let limit_plus_one = i32::try_from(limit).unwrap_or(i32::MAX).saturating_add(1);

        // Per-root scoping is computed as bind PREPARATION (not row
        // filtering): when the composite filter constrains objects (today:
        // ProjectFilterMixin via objects_expr), a single indexed EXISTS
        // probe answers the only question asked — "does this root's project
        // pass the filter" — instead of loading every matching project's
        // id.  With no filter, the root's project passes through.  The
        // resulting bind is `[project_id]` or `[]` — an empty array yields
        // zero rows, the uniform empty shard for a filtered-out root.  No
        // special-casing per filter type — any future FilterLeaf that
        // implements objects_expr is picked up automatically (the typed
        // expression is applied verbatim inside the probe).
        let passes = match composite_filter.compose_objects() {
            Some(expr) => diesel::select(diesel::dsl::exists(
                objects::table
                    .filter(expr)
                    .filter(objects::project_id.eq(project_id)),
            ))
            .traced(SqlPath::DirectLoad)
            .get_result::<bool>(&mut *connection)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to probe project visibility for search: {}", e))?,
            None => true,
        };
        let project_ids: Vec<i32> = if passes { vec![project_id] } else { Vec::new() };

        // Variant 3 (whole_word=true, case_sensitive=false) uses the tsvector
        // pre-filter and does not reference $3; binding the LIKE pattern
        // anyway makes PostgreSQL 16 reject the prepared statement
        // ("wrong number of parameters").  Bind $3 only when the SQL
        // actually uses it.
        let uses_like_pattern = !(whole_word && !case_sensitive);
        let like_pattern = if uses_like_pattern {
            Some(make_like_pattern(query))
        } else {
            None
        };

        let sql = build_search_sql(whole_word, case_sensitive, eph_branch, scope);

        let traced;
        let rows: Vec<SearchMatchRow> = match like_pattern.as_ref() {
            Some(pat) => {
                let query = diesel::sql_query(&sql)
                    .bind::<Text, _>(query)
                    .bind::<Integer, _>(limit_plus_one)
                    .bind::<Text, _>(pat)
                    .bind::<Array<Integer>, _>(&project_ids)
                    .bind::<Array<BigInt>, _>(visible_layers);
                traced = super::sql_trace::record_limited(
                    SqlPath::DirectLoad,
                    &query,
                    limit_plus_one.into(),
                );
                query.load::<SearchMatchRow>(&mut *connection).await
            }
            None => {
                let query = diesel::sql_query(&sql)
                    .bind::<Text, _>(query)
                    .bind::<Integer, _>(limit_plus_one)
                    .bind::<Array<Integer>, _>(&project_ids)
                    .bind::<Array<BigInt>, _>(visible_layers);
                traced = super::sql_trace::record_limited(
                    SqlPath::DirectLoad,
                    &query,
                    limit_plus_one.into(),
                );
                query.load::<SearchMatchRow>(&mut *connection).await
            }
        }
        .map_err(|e| anyhow::anyhow!("Failed to run search content query: {}", e))?;
        super::sql_trace::note_rows(traced, rows.len());

        let truncated = rows.len() > limit;
        let matches: Vec<SearchMatchRow> = rows.into_iter().take(limit).collect();
        Ok((matches, truncated))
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

/// Holds a pooled connection with an open transaction for atomic ephemeral layer
/// create+populate. Created by `Index::create_eph_layer`.
///
/// The caller must call `commit()` or `rollback()`. If dropped without either
/// (e.g. early `?` return), the pool's `RecyclingMethod::CustomQuery("ROLLBACK")`
/// cleans up the stale transaction on next checkout.
pub struct EphTransaction<'a> {
    conn: bb8::PooledConnection<'a, AsyncPgConnection>,
    layer_id: i64,
    created: bool,
    /// Value of `layers.truncated` as observed when the layer was opened.
    /// On a cache hit this is what the layer's original creator wrote.  On a
    /// cache miss it is the freshly-inserted default (false); the populate
    /// callback may flip it via [`mark_truncated`].
    truncated_on_open: bool,
    finished: bool,
}

impl<'a> EphTransaction<'a> {
    pub fn layer_id(&self) -> i64 {
        self.layer_id
    }

    /// The transaction's own connection, for populate closures that defer
    /// their (read-only) queries into the cache-miss path — e.g.
    /// [`Index::search_content_matches_on`].  The connection is inside the
    /// open layer transaction; callers must not issue transaction-control
    /// statements on it.
    pub fn connection(&mut self) -> &mut AsyncPgConnection {
        &mut *self.conn
    }

    pub fn created(&self) -> bool {
        self.created
    }

    /// Whether this layer was already marked truncated when opened.  Used by
    /// [`Index::with_eph_layer`] to return the right `truncated` value on a
    /// cache hit (when the populate callback does not run).
    pub fn truncated_on_open(&self) -> bool {
        self.truncated_on_open
    }

    /// Insert a batch of rows into this layer, scoped to one project: rows
    /// whose object (or explicit `project_id`, for symbols) does not belong
    /// to `project_id` are filtered out by the SQL itself — a per-root layer
    /// contains exactly one project's rows, and the partitioning lives in
    /// the insert statements, never in Rust.  Note the resulting
    /// micro-semantic: an instance/ref naming an object outside the project
    /// is silently dropped by the JOIN rather than raising an FK error
    /// (only reachable via hand-written `layer {}` ops; these inserts are
    /// already non-exact via ON CONFLICT DO NOTHING).
    /// Returns the IDs of inserted symbols (in insertion order).
    pub async fn insert_batch(&mut self, batch: &LayerBatch, project_id: i32) -> Result<Vec<i64>> {
        let symbol_ids = self
            .insert_symbols_scoped(&batch.symbols, project_id)
            .await?;
        self.insert_instances_scoped(&batch.instances, project_id)
            .await?;
        self.insert_refs_scoped(&batch.refs, project_id).await?;
        Ok(symbol_ids)
    }

    async fn insert_symbols_scoped(
        &mut self,
        rows: &[EphSymbolRow],
        project_id: i32,
    ) -> Result<Vec<i64>> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        use diesel::sql_types::{Array, BigInt, Integer, Nullable, Text};

        let layer_id = self.layer_id;
        let conn = &mut *self.conn;

        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        let paths: Vec<&str> = rows.iter().map(|r| r.path.as_str()).collect();
        let project_ids: Vec<i32> = rows.iter().map(|r| r.project_id).collect();
        let symbol_types: Vec<i32> = rows.iter().map(|r| r.symbol_type).collect();
        let scopes: Vec<Option<i32>> = rows.iter().map(|r| r.scope).collect();
        let leaf_names: Vec<&str> = rows.iter().map(|r| r.leaf_name.as_str()).collect();

        let inserted: Vec<IdRow> = diesel::sql_query(
            "INSERT INTO index.symbols (id, name, symbol_path, project_id, symbol_type, symbol_scope, leaf_name, layer) \
             SELECT nextval('index.eph_symbol_id_seq'), \
                    t.name, t.path::ltree, t.project_id, t.symbol_type, t.scope, t.leaf_name, $7 \
             FROM UNNEST($1::text[], $2::text[], $3::int4[], $4::int4[], $5::int4[], $6::text[]) \
             AS t(name, path, project_id, symbol_type, scope, leaf_name) \
             WHERE t.project_id = $8 \
             RETURNING id"
        )
            .bind::<Array<Text>, _>(&names)
            .bind::<Array<Text>, _>(&paths)
            .bind::<Array<Integer>, _>(&project_ids)
            .bind::<Array<Integer>, _>(&symbol_types)
            .bind::<Array<Nullable<Integer>>, _>(&scopes)
            .bind::<Array<Text>, _>(&leaf_names)
            .bind::<BigInt, _>(layer_id)
            .bind::<Integer, _>(project_id)
            .traced(SqlPath::LayerPopulate)
            .get_results(conn)
            .await
            .map_err(|e| explain_eph_insert_err("Failed to batch insert eph symbols", e))?;

        Ok(inserted.into_iter().map(|r| r.id).collect())
    }

    async fn insert_instances_scoped(
        &mut self,
        rows: &[EphInstanceRow],
        project_id: i32,
    ) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let layer_id = self.layer_id;

        // One statement for the whole batch.  An ephemeral instance is placed
        // inside the innermost PERSISTENT instance containing it, so no row in
        // the batch depends on another row in the batch and the insert order
        // carries no meaning.
        //
        // This used to run outermost-first, one statement per level of nesting
        // within the batch, so a `search("a") { search("b") }` inner match
        // could be numbered inside the outer one.  That premise was wrong in
        // two ways.  The two searches materialise into SEPARATE layers, so
        // they were never in one batch to begin with; and letting one layer's
        // row site another layer's row makes a CACHED layer's numbering depend
        // on whichever query happened to populate it first.  Placement has to
        // be a function of persistent data alone, which is what `si.layer > 0`
        // in the owner lookup now enforces.
        let refs: Vec<&EphInstanceRow> = rows.iter().collect();
        self.insert_instance_level(&refs, project_id, layer_id)
            .await
    }

    async fn insert_instance_level(
        &mut self,
        rows: &[&EphInstanceRow],
        project_id: i32,
        layer_id: i64,
    ) -> Result<()> {
        use diesel::sql_types::{Array, BigInt, Integer};
        let conn = &mut *self.conn;

        let sym_ids: Vec<i64> = rows.iter().map(|r| r.symbol_id).collect();
        let object_ids: Vec<i32> = rows.iter().map(|r| r.object_id).collect();
        let starts: Vec<i32> = try_offsets(rows.iter().map(|r| r.start), "start")?;
        let ends: Vec<i32> = try_offsets(rows.iter().map(|r| r.end), "end")?;
        let instance_types: Vec<i32> = rows.iter().map(|r| r.instance_type).collect();

        diesel::sql_query(
            // An ephemeral instance has to take a place in the object's DFS
            // order, or it falls outside every interval and the engine cannot
            // see it at all.  This is what the sparse stride is for: slot it
            // just inside its owner -- the innermost persistent instance whose
            // extent contains it -- without renumbering anything.
            //
            // Offsets start at +2 because +1 is where a ref of the same owner
            // sits, and an instance placed there would swallow the owner's own
            // references.  The whole batch must fit in the gap between the
            // owner and its first real child, which is one stride wide.
            //
            // The slot ordinal is therefore taken PER OWNER, not per batch.
            // `WITH ORDINALITY` numbers 1..N across the entire UNNEST, so a
            // fixed-width slot keyed on it overflows once the batch -- not the
            // owner -- exceeds the stride: 200 matches in 200 DIFFERENT files
            // was enough, and the late ones landed inside whichever real
            // declaration happened to occupy that number.  Nothing detects it;
            // the row simply reports as a descendant of a symbol it has no
            // relation to.
            //
            // So partition by owner and clamp to what the gap holds:
            //
            //     slot  = min(row_number within owner, 1022)
            //     enter = base + 1 + slot
            //     exit  = base + 2 + slot
            //
            // AN EPHEMERAL INSTANCE IS A LEAF -- width 1, containing nothing.
            // That is not a new limitation, it is already the case: a ref sits
            // at `base + 1`, below every slot, and the `si.layer > 0` owner
            // rule stops an ephemeral row owning another.
            // `references.rs` requires `sr.dfs_enter < from_inst.dfs_exit`,
            // which the old 8-wide slot already failed for its own refs.  So
            // those 7 interior numbers were dead space.
            //
            // Making them leaves buys three things.  Capacity goes 127 -> 1022
            // per owner, above DEFAULT_READ_CAP, so the clamp is unreachable in
            // practice rather than a documented caveat.  `dfs_enter` stays
            // unique per object for ephemeral rows too.  And LAMINARITY BECOMES
            // AUTOMATIC: width-1 integer intervals cannot partially overlap,
            // whatever picks the ordinal, so two rows under one owner from
            // different batches are always siblings -- a property the old fixed
            // grid provided only by construction, and which a batch-sized slot
            // width destroyed when that was tried.
            //
            // Slot 1022 ends at `base + 1024`, exactly where the owner's first
            // real child begins; strict containment excludes it, so nothing real
            // is ever swallowed.  That also makes DFS_STRIDE the exact width an
            // owner needs, rather than a derived 1018.
            //
            // PAST 1022 ROWS the slots repeat, and what that means changed when
            // the DFS position became an instance's identity: colliding rows
            // used to coexist as siblings with equal intervals, and now the
            // second one hits `symbol_instances_layer_uq (object_id, dfs_enter,
            // layer)` and is DROPPED by the `ON CONFLICT DO NOTHING` below.
            // Unreachable through `search()` and `loc()`, whose match sets are
            // bounded by DEFAULT_READ_CAP = 1000 < 1022 in a single statement,
            // and each populate issues exactly one instance insert.  Reachable
            // only from a hand-written `layer { … }` op naming more than 1022
            // instances under one owner, which would silently lose the excess.
            //
            // The same change removed the dedup this statement used to get for
            // free: the old index was (symbol, object_id, offset_range, layer),
            // so two identical instance rows in one batch collapsed to one.
            // They no longer do -- they take different slots.  No caller
            // produces them (a content scan yields distinct ranges; `loc()`
            // gives every match its own symbol), so this is a `layer { … }`
            // nicety that was never a stated rule.
            //
            // Nesting ephemeral rows is NOT what the spare width was for.  It
            // needs sequenced materialisation -- an inner search scoped to an
            // outer one, so the byte ranges genuinely nest and the layer chain
            // keeps placement deterministic.  Inventing an order here would
            // claim containment the bytes do not support.
            //
            // WHERE A MATCH SITS is `PLACED_IN_LATERAL`, shared with
            // `insert_refs_scoped`.
            //
            // FOLDING PLAYS NO PART.  There used to be an exclusion here,
            // `NOT si.folded`, on the argument that a macro's expansion "owns
            // no text": every byte of `CHECK(sizeof(struct x))` was typed by
            // the caller, so a match there had to be the calling function's.
            // It still is.  The declaration `CHECK` generates lies inside the
            // function's interval, so a match placed in it is inside the
            // function too, and `func("f") { search("x") }` finds it by the
            // interval alone.  Whether the generated declaration is LISTED is
            // its symbol's `folded`, read by the traversal filter and by
            // nothing here.
            format!(
            "INSERT INTO index.symbol_instances \
                 (id, symbol, object_id, offset_range, instance_type, layer, \
                  nesting_level, dfs_enter, dfs_exit) \
             SELECT nextval('index.eph_instance_id_seq'), \
                    s.symbol_id, s.object_id, int4range(s.start_off, s.end_off), s.instance_type, $6, \
                    s.own_level + 1, \
                    s.base + 1 + s.slot, \
                    s.base + 2 + s.slot \
             FROM ( \
                 SELECT t.symbol_id, t.object_id, t.start_off, t.end_off, t.instance_type, \
                        COALESCE(own.nesting_level, 0) AS own_level, \
                        COALESCE(own.dfs_enter, 0)     AS base, \
                        LEAST(ROW_NUMBER() OVER w, 1022) AS slot \
                 FROM UNNEST($1::int8[], $2::int4[], $3::int4[], $4::int4[], $5::int4[]) \
                 WITH ORDINALITY \
                 AS t(symbol_id, object_id, start_off, end_off, instance_type, ord) \
                 JOIN index.objects o ON o.id = t.object_id AND o.project_id = $7 \
                 {PLACED_IN_LATERAL} \
                 WINDOW w AS (PARTITION BY t.object_id, COALESCE(own.dfs_enter, 0) \
                              ORDER BY t.start_off, t.end_off, t.ord) \
             ) s \
             ON CONFLICT DO NOTHING"
        ))
            .bind::<Array<BigInt>,  _>(&sym_ids)
            .bind::<Array<Integer>, _>(&object_ids)
            .bind::<Array<Integer>, _>(&starts)
            .bind::<Array<Integer>, _>(&ends)
            .bind::<Array<Integer>, _>(&instance_types)
            .bind::<BigInt, _>(layer_id)
            .bind::<Integer, _>(project_id)
            .traced(SqlPath::LayerPopulate)
            .execute(conn)
            .await
            .map_err(|e| explain_eph_insert_err("Failed to batch insert eph instances", e))?;
        Ok(())
    }

    async fn insert_refs_scoped(&mut self, rows: &[EphRefRow], project_id: i32) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        use diesel::sql_types::{Array, BigInt, Integer};

        let layer_id = self.layer_id;
        let conn = &mut *self.conn;

        let to_symbols: Vec<i64> = rows.iter().map(|r| r.to_symbol).collect();
        let from_objects: Vec<i32> = rows.iter().map(|r| r.from_object).collect();
        let starts: Vec<i32> = try_offsets(rows.iter().map(|r| r.start), "start")?;
        let ends: Vec<i32> = try_offsets(rows.iter().map(|r| r.end), "end")?;

        diesel::sql_query(
            // Same placement as ephemeral instances, except a ref is a point:
            // it sits one step inside the instance it is placed in rather
            // than taking an interval.  `PLACED_IN_LATERAL` is the rule.
            format!(
                "INSERT INTO index.symbol_refs \
                 (id, to_symbol, from_object, from_offset_range, layer, \
                  nesting_level, dfs_enter) \
             SELECT nextval('index.eph_ref_id_seq'), \
                    t.to_symbol, t.object_id, int4range(t.start_off, t.end_off), $5, \
                    COALESCE(own.nesting_level, 0) + 1, \
                    COALESCE(own.dfs_enter, 0) + 1 \
             FROM UNNEST($1::int8[], $2::int4[], $3::int4[], $4::int4[]) \
             AS t(to_symbol, object_id, start_off, end_off) \
             JOIN index.objects o ON o.id = t.object_id AND o.project_id = $6 \
             {PLACED_IN_LATERAL} \
             ON CONFLICT DO NOTHING"
            ),
        )
        .bind::<Array<BigInt>, _>(&to_symbols)
        .bind::<Array<Integer>, _>(&from_objects)
        .bind::<Array<Integer>, _>(&starts)
        .bind::<Array<Integer>, _>(&ends)
        .bind::<BigInt, _>(layer_id)
        .bind::<Integer, _>(project_id)
        .traced(SqlPath::LayerPopulate)
        .execute(conn)
        .await
        .map_err(|e| explain_eph_insert_err("Failed to batch insert eph refs", e))?;
        Ok(())
    }

    /// Flip the 2-PC `populated` flag for this layer to `TRUE`.  Called by
    /// [`Index::with_eph_layer`] just before COMMIT once the populate batch
    /// has succeeded.  Must run inside the same transaction as the populate
    /// inserts so the flag and the rows commit atomically.
    pub async fn mark_populated(&mut self) -> Result<()> {
        use crate::schema_diesel::layers;
        diesel::update(layers::table.filter(layers::id.eq(self.layer_id)))
            .set(layers::populated.eq(true))
            .traced(SqlPath::LayerPopulate)
            .execute(&mut *self.conn)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to mark eph layer populated: {}", e))?;
        Ok(())
    }

    /// Record whether the populate batch was truncated by a result cap.  Called
    /// by [`Index::with_eph_layer`] just before COMMIT on a freshly-inserted
    /// layer (cache miss).  Cache hits do NOT call this — they inherit the
    /// value already on the row (see `truncated_on_open`).
    pub async fn mark_truncated(&mut self, truncated: bool) -> Result<()> {
        use crate::schema_diesel::layers;
        diesel::update(layers::table.filter(layers::id.eq(self.layer_id)))
            .set(layers::truncated.eq(truncated))
            .traced(SqlPath::LayerPopulate)
            .execute(&mut *self.conn)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to mark eph layer truncated: {}", e))?;
        Ok(())
    }

    /// COMMIT the transaction. Consumes self, returns the connection to the pool.
    pub async fn commit(mut self) -> Result<()> {
        diesel::sql_query("COMMIT")
            .traced(SqlPath::LayerPopulate)
            .execute(&mut *self.conn)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to COMMIT eph transaction: {}", e))?;
        self.finished = true;
        Ok(())
    }

    /// ROLLBACK the transaction. Consumes self.
    pub async fn rollback(mut self) -> Result<()> {
        let _ = diesel::sql_query("ROLLBACK")
            .traced(SqlPath::LayerPopulate)
            .execute(&mut *self.conn)
            .await;
        self.finished = true;
        Ok(())
    }
}

impl Drop for EphTransaction<'_> {
    fn drop(&mut self) {
        if !self.finished {
            // Cannot issue async ROLLBACK from Drop. The pool's
            // RecyclingMethod::CustomQuery("ROLLBACK") will clean up the stale
            // transaction when this connection is next checked out.
            tracing::error!(
                layer_id = self.layer_id,
                "EphTransaction dropped without commit/rollback — \
                 pool will ROLLBACK on next checkout"
            );
        }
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

    /// A READ FOR ANY REFERENCE IS THE STATEMENT IT WAS.  Every read that
    /// takes a reference test renders `RefTest::EVERY` as nothing at all, and
    /// a narrower test exactly once, on the reference row it reads -- so the
    /// two texts differ, and with them the SQL-cache keys.  No database.
    #[test]
    fn every_read_renders_its_test_and_any_reference_renders_none() {
        use crate::roles::Roles;

        fn text<Q: diesel::query_builder::QueryFragment<Pg>>(query: &Q) -> String {
            format!("{:?}", diesel::debug_query::<Pg, _>(query))
        }
        fn with(relations: Vec<Relation>, outer: String) -> String {
            text(&With::new(relations, ProbeSurvivors { sql: outer }))
        }

        let eph = EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 424242,
            name: "p1".to_string(),
            hash: vec![0x42; 32],
        }]);
        let vis = EphVisibility::combined(&eph);
        let seed = InstanceSet::Ids(vec![1, 2]);
        let candidates = Relation::new(
            "probe_candidates",
            EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                .sql("SELECT 1")
                .build(),
        );
        let candidates = candidates.name().clone();

        let reads = |test: RefTest| -> Vec<(&'static str, String)> {
            let role = |parents: bool| {
                with(
                    vec![Relation::new(
                        "role",
                        refs_role_cte_body(&seed, parents, test, &vis),
                    )],
                    "SELECT 1".to_string(),
                )
            };
            let walk = |neighbour: ProbeNeighbour| {
                let mut kinds = neighbour.walk(10, &vis);
                assert_eq!(kinds.len(), 1);
                let (relations, admits) = kinds.remove(0);
                with(relations, admits)
            };
            let tested = |neighbour: ProbeNeighbour| {
                let (relations, test) = neighbour.test(0, &candidates, &vis);
                with(relations, test)
            };
            let ask = |step: AskStep| {
                text(&ask_statement(
                    &[1],
                    &[2],
                    AskSide::Parents,
                    step,
                    test,
                    Some(10),
                    &vis,
                ))
            };
            let edge = Edge::references(test);
            vec![
                (
                    "the parents family and the derive of parents",
                    text(&build_parents_query(vec![1, 2], test, &vis)),
                ),
                (
                    "the children family and the derive of children",
                    text(&build_children_query(&seed, test, &vis)),
                ),
                ("the role of what is referred to", role(false)),
                ("the role of what refers", role(true)),
                (
                    "the walk from a parent",
                    walk(ProbeNeighbour::parent(vec![1, 2], edge)),
                ),
                (
                    "the walk from a child",
                    walk(ProbeNeighbour::child(vec![1, 2], edge)),
                ),
                (
                    "the test against a parent",
                    tested(ProbeNeighbour::parent(vec![1, 2], edge)),
                ),
                (
                    "the test against a child",
                    tested(ProbeNeighbour::child(vec![1, 2], edge)),
                ),
                (
                    "the ask from the children",
                    ask(AskStep::ReferencesToChildren),
                ),
                (
                    "the ask from the parents",
                    ask(AskStep::ReferencesInParents),
                ),
            ]
        };

        let calls = RefTest::stating(Roles::CALL).unwrap();
        let any = reads(RefTest::EVERY);
        let narrowed = reads(calls);
        assert_eq!(any.len(), narrowed.len());
        for ((read, any), (_, narrowed)) in any.iter().zip(&narrowed) {
            assert!(
                !any.contains("roles &") && !any.contains("relation NOT IN"),
                "{read}: any reference is no condition, got: {any}"
            );
            let condition = [" sr", " t", "symbol_refs"]
                .iter()
                .filter_map(|alias| passes(alias.trim(), calls))
                .find(|condition| narrowed.contains(condition.as_str()))
                .unwrap_or_else(|| panic!("{read}: the test is not rendered, got: {narrowed}"));
            assert_eq!(
                narrowed.matches("roles &").count(),
                1,
                "{read}: the test is rendered once ({condition}), got: {narrowed}"
            );
            assert_ne!(any, narrowed, "{read}: two tests, two cache keys");
        }
    }

    /// Pins the disjointness property of the partition at the SQL level,
    /// with no database: the eph-branch instantiation must render the
    /// `NOT (...all recorded columns = ANY($roots)...)` guard over every
    /// selected-row eph column, and the persistent instantiation must not
    /// embed the chain ids anywhere (its rendered SQL + binds are the cache
    /// key — chain-freedom IS the sharing guarantee; root ids in the binds
    /// are by design, they scope the key to the visible projects).
    #[test]
    fn branch_sql_renders_guard_and_stays_chain_free() {
        let mut eph = EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 424242,
            name: "p1".to_string(),
            hash: vec![0x42; 32],
        }]);
        eph.push_materialisation(&[(424242, -7)]);

        let evis = EphVisibility::eph_touching(&eph);
        let eq = build_parents_query(vec![1, 2], RefTest::EVERY, &evis).filter(evis.guard());
        let esql = format!("{:?}", diesel::debug_query::<Pg, _>(&eq));
        // Three tables, because the query no longer joins the referenced
        // symbol's own rows — `si2` inside the `to_symbol` probe resolves that
        // side instead, and carries its own visibility predicate, so the
        // property is unchanged: every table the query reads is covered.
        for col in [
            "symbol_refs.layer",
            "parent_decls.layer",
            "parent_symbols.layer",
            "si2.layer",
        ] {
            assert!(
                esql.contains(&format!("{col} = ANY(")),
                "eph branch must render visibility for {col}, got: {esql}"
            );
        }
        assert!(
            esql.contains(
                "NOT (symbol_refs.layer > 0 AND parent_decls.layer > 0 AND \
                 parent_symbols.layer > 0)"
            ),
            "eph branch must render the bind-free sign-form disjointness guard \
             over every recorded column, got: {esql}"
        );

        let pvis = EphVisibility::root_only(&eph);
        let pq = build_parents_query(vec![1, 2], RefTest::EVERY, &pvis).filter(pvis.guard());
        let psql = format!("{:?}", diesel::debug_query::<Pg, _>(&pq));
        assert!(
            psql.contains("parent_symbols.layer = ANY("),
            "persistent branch pins columns to the root set, got: {psql}"
        );
        assert!(
            psql.contains("424242"),
            "persistent branch binds the root ids — they scope the cache key \
             to the visible projects, got: {psql}"
        );
        assert!(
            !psql.contains("-7"),
            "persistent branch must not embed chain ids — its rendered SQL is \
             the chain-free cache key, got: {psql}"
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
        let filter = CompositeFilter::and(vec![]);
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
            let filter = CompositeFilter::and(vec![]);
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
