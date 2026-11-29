//! Probes: the reads that size a statement, or find what passes its
//! neighbours' tests, before it is read; and the asks of `which_relate`.

use super::*;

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

impl Index {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
