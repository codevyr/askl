//! A drive: one read of a statement's rows, as one value.
//!
//! A statement's own read (`select_current`) and the probe between resolved
//! neighbours are the same operator: rows are led to by a DRIVER, kept if
//! they pass the statement's predicate and every TEST, and read up to a
//! LIMIT.  A [`Drive`] says which, and [`Drive::render`] writes it: one
//! `match` per enum, each arm calling the builders of the relation modules
//! (`sql/`) that wrote the same SQL before, so the text and binds are the
//! ones they always were.
//!
//! The enums hold what is rendered today and nothing else.  A new operator
//! is a new variant, and a variant without a rendering does not compile.

use super::*;

/// One read of a statement's rows: what leads to them, what each must pass,
/// how far the driver is read, how many rows are read, in what order.
///
/// Built by its two constructors only, which is what keeps a driver and
/// its tests, fence and limit together as today's reads have them:
/// [`Drive::own_read`] (the index drives, no test, no fence) and
/// [`Drive::between`] (a neighbour is walked, the others tested, the walk
/// fenced).
#[derive(Debug, Clone)]
pub struct Drive {
    /// What every row must satisfy, about the row alone.
    predicate: NodePredicate,
    driver: Driver,
    /// Each must hold of a row for it to be kept.
    tests: Vec<Test>,
    /// The `LIMIT` the rows are read with.
    limit: ReadLimit,
    fence: Fence,
    order: Order,
}

/// What leads to a drive's rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Driver {
    /// The index: every row the predicate selects.  A statement's own read.
    Index,
    /// A resolved neighbour, walked along each kind of relation the edge to
    /// it accepts (one arm each, `Arm`), the rows the arms lead to unioned.  The probe
    /// between neighbours.
    Walk(ProbeNeighbour),
}

/// What a row of a drive must pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Test {
    /// The row relates to one of the neighbour's instances, on the
    /// neighbour's side, by some relation the edge between them accepts.
    Exists(ProbeNeighbour),
}

/// How far a drive's driver is read before what it leads to is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fence {
    /// Nothing is fenced: the index drives, and there is no walk to bound.
    Open,
    /// The first relation of each arm of a walk reads at most this many
    /// rows -- for "what refers to this", the references themselves, before
    /// they fan out into the declarations around them.  Past it the walk is
    /// not all there, and the drive is [`ProbeOutcome::Capped`].
    Rows(i64),
}

impl Fence {
    /// `relation`, read no further than the fence.
    fn bound(self, relation: Relation) -> Relation {
        match self {
            Fence::Open => relation,
            Fence::Rows(rows) => relation.bounded(rows),
        }
    }
}

/// The order a drive's rows come in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// No `ORDER BY`: the rows come in the plan's order, and a cut read
    /// stops wherever the plan reached.  Cut reads are unordered by the
    /// user's decision (R6b, dropped).
    Unordered,
}

/// A drive's SQL, by what its rows are.
pub(super) enum Rendered {
    /// The statement's rows themselves ([`Driver::Index`]).
    Rows(CurrentQuery<'static>),
    /// The ids of the rows that pass, and the overflow row when a fenced
    /// step ran past its fence ([`Driver::Walk`]).
    Ids(With<ProbeSurvivors>),
}

impl Drive {
    /// A statement's own read: the rows its predicate selects, up to
    /// `limit`.
    pub fn own_read(predicate: NodePredicate, limit: ReadLimit) -> Self {
        Self {
            predicate,
            driver: Driver::Index,
            tests: Vec::new(),
            limit,
            fence: Fence::Open,
            order: Order::Unordered,
        }
    }

    /// The probe between resolved neighbours: `walked` is walked, each of
    /// `tests` is checked per row, and the answer is whole or nothing at
    /// `cap` rows.  The walk is fenced at [`PROBE_ROLE_ROWS_PER_CAP`] rows per
    /// row of the cap.
    pub fn between(
        predicate: NodePredicate,
        walked: ProbeNeighbour,
        tests: Vec<Test>,
        cap: usize,
    ) -> Self {
        Self {
            predicate,
            driver: Driver::Walk(walked),
            tests,
            limit: ReadLimit::one_more_than(cap),
            fence: Fence::Rows((cap.max(1) * PROBE_ROLE_ROWS_PER_CAP) as i64),
            order: Order::Unordered,
        }
    }

    pub fn driver(&self) -> &Driver {
        &self.driver
    }

    pub fn tests(&self) -> &[Test] {
        &self.tests
    }

    pub fn limit(&self) -> ReadLimit {
        self.limit
    }

    pub fn fence(&self) -> Fence {
        self.fence
    }

    /// The drive as SQL under `vis`.
    pub(super) fn render(&self, vis: &EphVisibility) -> Rendered {
        match self.order {
            Order::Unordered => {}
        }
        match &self.driver {
            Driver::Index => {
                // `own_read` gives the index no test and no fence.
                debug_assert!(self.tests.is_empty() && self.fence == Fence::Open);
                let mut q = build_current_query(vis);
                if let Some(expr) = self.predicate.compose_current(vis) {
                    q = q.filter(expr);
                }
                Rendered::Rows(q.limit(self.limit.get()))
            }
            Driver::Walk(walked) => {
                use super::relation::PROBE_OVERFLOW;

                // The walk, and the candidates it leads to: one arm per kind
                // of relation the edge to the driver accepts.
                let mut relations: Vec<Relation> = Vec::new();
                let mut arms: Vec<Box<dyn diesel::query_builder::QueryFragment<Pg> + Send>> =
                    Vec::new();
                for (walk, admits) in walked.walk(self.fence, vis) {
                    let mut arm = build_current_id_query(vis);
                    if let Some(expr) = self.predicate.compose_current(vis) {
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
                let candidates =
                    Relation::new("probe_candidates", super::relation::UnionOf::new(arms));
                let candidates_name = candidates.name().clone();
                relations.push(candidates);

                let mut survivors = format!("SELECT c.id FROM {candidates_name} c");
                for (k, test) in self.tests.iter().enumerate() {
                    let (steps, test) = match test {
                        Test::Exists(neighbour) => neighbour.test(k, &candidates_name, vis),
                    };
                    relations.extend(steps);
                    survivors.push_str(if k == 0 { " WHERE " } else { " AND " });
                    survivors.push_str(&test);
                }
                survivors.push_str(&format!(" LIMIT {}", self.limit.get()));

                Rendered::Ids(
                    With::new(relations, ProbeSurvivors { sql: survivors })
                        .or_overflow_row(format!("{PROBE_OVERFLOW}::bigint")),
                )
            }
        }
    }
}

impl ProbeOutcome {
    /// What a walk's rows say, read under `limit`: `Resolved` when they are
    /// all there and no fenced step ran past its fence, else `Capped`, and
    /// the rows are dropped.  A cut walk is no answer.
    fn of_walk(limit: ReadLimit, rows: &[i64]) -> Self {
        use super::relation::PROBE_OVERFLOW;
        if limit.is_cut(rows.len()) || rows.contains(&PROBE_OVERFLOW) {
            ProbeOutcome::Capped
        } else {
            ProbeOutcome::Resolved(Set::canonical(SymbolInstanceId::all(rows.iter().copied())))
        }
    }
}

impl Index {
    /// Probe a statement BETWEEN resolved neighbours: walk from one, test
    /// the others ([`Drive::between`]).
    ///
    /// [`Self::probe_instance_ids`] binds every neighbour as a role, and each
    /// role must fit its budget alone.  That is the right question for one
    /// neighbour and the wrong one for two: `mod("amdgpu") { { "spinlock_t" } }`
    /// has 134 rows between a module that holds 46,500 instances and a type
    /// 15,000 declarations use, and neither side fits.  An intersection needs
    /// ONE side enumerated.
    ///
    /// So the driver is walked -- its points read under the fence, the
    /// candidates they lead to kept if they pass the predicate -- and every
    /// test is checked per candidate, in SQL.  Only the walk is fenced: a
    /// tested neighbour of any size cannot make the probe say "too many".
    /// The answer is `Resolved` when the walk was read whole and the
    /// survivors fit the cap, `Capped` otherwise, never a partial set.
    ///
    /// Walking from a neighbour and testing against it are the same relation
    /// (`ProbeNeighbour::walk` / `::test`); a test pins that they agree.
    ///
    /// A statement's own read is driven by the index and read with its rows,
    /// by [`Self::find_symbol`]; it is not probed here.
    pub async fn drive(&self, drive: &Drive, eph: &EphContext) -> Result<ProbeOutcome> {
        let walked = match &drive.driver {
            Driver::Walk(walked) => walked,
            Driver::Index => anyhow::bail!("a statement's own read is read by find_symbol"),
        };
        anyhow::ensure!(
            !walked.arms().is_empty(),
            "a probe walks from a neighbour it relates to"
        );
        let _span = tracing::info_span!(
            "drive",
            limit = drive.limit.get(),
            driver = walked.len(),
            tested = drive.tests.len()
        )
        .entered();
        let t0 = std::time::Instant::now();

        let vis = EphVisibility::combined(eph);
        let Rendered::Ids(query) = drive.render(&vis) else {
            anyhow::bail!("a walk renders the ids of its rows");
        };
        let rows: std::sync::Arc<Vec<i64>> = self.cached_load_limited(drive.limit, query).await?;

        let outcome = ProbeOutcome::of_walk(drive.limit, &rows);
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            rows = rows.len(),
            capped = matches!(outcome, ProbeOutcome::Capped),
            "drive completed",
        );
        Ok(outcome)
    }
}

/// A resolved neighbour of the statement a probe is about, for
/// [`Drive::between`]: its instances, which side of the statement it is
/// on, and the kinds of relation the edge between them accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeNeighbour {
    ids: Vec<SymbolInstanceId>,
    /// The neighbour is the statement's parent: the statement's rows are what
    /// it holds or refers to.  Otherwise it is a child: the statement's rows
    /// are what holds it or refers to it.
    parent_side: bool,
    /// The edge between the statement and this neighbour: walking from the
    /// neighbour and testing against it both read the references its test
    /// admits, and containment if it accepts it.
    edge: Edge,
}

/// One kind of relation a walk from a neighbour reads, by the side the
/// neighbour is on.  Each renders one arm of the walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arm {
    /// From a parent: the symbols referred to from within its instances.
    ReferencesIn(RefTest),
    /// From a child: the instances around the references to its symbols.
    ReferencesTo(RefTest),
    /// From a parent: the instances its extents hold.
    HeldBy,
    /// From a child: the instances whose extents hold it.
    Holding,
}

impl ProbeNeighbour {
    /// The statement's parent, related along `edge`.  Its ids are all of
    /// it: the probe walks from them and tests against them.
    pub fn parent(ids: Set<SymbolInstanceId, Whole>, edge: Edge) -> Self {
        Self::new(ids, true, edge)
    }

    /// One of the statement's children; its ids all of it, as for a parent.
    pub fn child(ids: Set<SymbolInstanceId, Whole>, edge: Edge) -> Self {
        Self::new(ids, false, edge)
    }

    fn new(ids: Set<SymbolInstanceId, Whole>, parent_side: bool, edge: Edge) -> Self {
        Self {
            // The binds are part of the SQL-cache key.
            ids: canonical_ids(ids.into_ids()),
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

    /// The kinds a walk from this neighbour reads: the references its edge
    /// admits, then containment if it accepts it.
    fn arms(&self) -> Vec<Arm> {
        let mut arms = Vec::new();
        if let Some(test) = self.edge.refs() {
            arms.push(if self.parent_side {
                Arm::ReferencesIn(test)
            } else {
                Arm::ReferencesTo(test)
            });
        }
        if self.edge.has() {
            arms.push(if self.parent_side {
                Arm::HeldBy
            } else {
                Arm::Holding
            });
        }
        arms
    }

    /// WALKING FROM this neighbour: the relations that enumerate what it
    /// leads to, each paired with the test that admits a row of the current
    /// query (`symbols` / `symbol_instances`) by it.
    ///
    /// Only the first relation of each kind is fenced, and it is fenced on
    /// what the walk READS: for "what refers to this", the references
    /// themselves, before they fan out into every declaration around them
    /// (`spinlock_t`: 5,001 references, 21,044 pairs).  Counted after the
    /// fan-out, a name with a few thousand uses can never drive.
    pub(super) fn walk(&self, fence: Fence, vis: &EphVisibility) -> Vec<(Vec<Relation>, String)> {
        let seed = self.seed();
        self.arms()
            .into_iter()
            .map(|arm| match arm {
                Arm::ReferencesIn(test) => {
                    let referred = fence.bound(Relation::new(
                        "probe_walk_referred",
                        references_in::role_body(&seed, test, vis),
                    ));
                    let admits = referred.name().holds("symbols.id", "symbol");
                    (vec![referred], admits)
                }
                Arm::ReferencesTo(test) => {
                    let points = fence.bound(Relation::new(
                        "probe_walk_points",
                        references_to::walk_points(&seed, test, vis),
                    ));
                    let around = Relation::new(
                        "probe_walk_referring",
                        references_to::walk_referring(&points, vis),
                    );
                    let admits = instance_member_sql(around.name());
                    (vec![points, around], admits)
                }
                Arm::HeldBy | Arm::Holding => {
                    let (name, seed_container) = match arm {
                        Arm::HeldBy => ("probe_walk_held", true),
                        _ => ("probe_walk_holding", false),
                    };
                    let related = fence.bound(Relation::new(
                        name,
                        has_role_cte_body(&seed, seed_container, vis),
                    ));
                    let admits = instance_member_sql(related.name());
                    (vec![related], admits)
                }
            })
            .collect()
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
    pub(super) fn test(
        &self,
        k: usize,
        candidates: &RelationName,
        vis: &EphVisibility,
    ) -> (Vec<Relation>, String) {
        relates_test(
            &self.seed(),
            self.parent_side,
            self.edge,
            &format!("probe_test_{k}"),
            candidates,
            vis,
        )
    }
}

/// TESTING AGAINST a neighbour whose rows are `seed` (ids, or a relation of
/// the same statement): the relations that decide which rows of
/// `candidates` relate to it along `edge`, named `<prefix>_extents`,
/// `<prefix>_has`, `<prefix>_refs`, and the test on a candidate `c`.  The
/// neighbour is the candidates' parent when `parent_side`.  The probe's test
/// ([`ProbeNeighbour::test`]).  The compiled core (`read/compiled.rs`,
/// `relates`) tests with the same arms, except that it reads "encloses a
/// reference to one of these symbols" from the smaller side.
fn relates_test(
    seed: &InstanceSet,
    parent_side: bool,
    edge: Edge,
    prefix: &str,
    candidates: &RelationName,
    vis: &EphVisibility,
) -> (Vec<Relation>, String) {
    let seed = seed.clone();
    {
        let mut relations = Vec::new();
        let mut tests: Vec<String> = Vec::new();

        let extents = Relation::new(
            format!("{prefix}_extents"),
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

        if edge.has() {
            let held = Relation::new(
                format!("{prefix}_has"),
                containment::held_test(candidates, &extents_name, parent_side),
            );
            tests.push(held.name().holds("c.id", "id"));
            relations.push(held);
        }
        let refs = edge.refs();
        if let (Some(test), true) = (refs, parent_side) {
            let referred = Relation::new(
                format!("{prefix}_refs"),
                references_in::lateral_test(candidates, &extents_name, test, vis),
            );
            tests.push(referred.name().holds("c.symbol", "symbol"));
            relations.push(referred);
        }
        if let (Some(test), false) = (refs, parent_side) {
            let refers = Relation::new(
                format!("{prefix}_refs"),
                references_to::lateral_test(candidates, &extents_name, test, vis),
            );
            tests.push(refers.name().holds("c.id", "id"));
            relations.push(refers);
        }
        (relations, format!("({})", tests.join(" OR ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_diesel::ExactNameMixin;

    fn text<Q: diesel::query_builder::QueryFragment<Pg>>(query: &Q) -> String {
        format!("{}", diesel::debug_query::<Pg, _>(query))
    }

    fn eph() -> EphContext {
        EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 424242,
            name: "p1".to_string(),
            hash: vec![0x42; 32],
        }])
    }

    fn ids(raw: &[i64]) -> Set<SymbolInstanceId, Whole> {
        Set::as_given(SymbolInstanceId::all(raw.iter().copied()))
    }

    /// Rendered as a walk: its text.
    fn walked(drive: &Drive, vis: &EphVisibility) -> String {
        match drive.render(vis) {
            Rendered::Ids(query) => text(&query),
            Rendered::Rows(_) => panic!("a walk renders ids"),
        }
    }

    /// `Driver::Index`: the statement's rows, under the predicate, the layers
    /// and the limit; no step, no fence.
    #[test]
    fn the_index_drives_a_plain_read_of_the_rows() {
        let eph = eph();
        let vis = EphVisibility::root_only(&eph);
        let drive = Drive::own_read(
            NodePredicate::leaf(ExactNameMixin::new("spinlock_t")),
            ReadLimit::rows(5),
        );
        assert_eq!(drive.driver(), &Driver::Index);
        assert!(drive.tests().is_empty());
        assert_eq!(drive.fence(), Fence::Open);
        let Rendered::Rows(query) = drive.render(&vis) else {
            panic!("the index renders the rows");
        };
        let sql = text(&query);
        assert!(sql.starts_with("SELECT "), "{sql}");
        assert!(!sql.contains("WITH ") && !sql.contains("probe_"), "{sql}");
        assert!(sql.contains(" LIMIT $"), "{sql}");
        let binds = sql.split("-- binds: ").nth(1).expect("binds");
        assert!(binds.contains("\"spinlock_t\""), "{binds}");
        assert!(
            binds.contains(", 5]"),
            "the limit is the last bind: {binds}"
        );
        assert_eq!(
            vis.members(),
            2,
            "an own read has two members, its symbol and its instance"
        );
    }

    /// `Driver::Walk`: one fenced arm per kind the edge accepts, unioned into
    /// the candidates, read to one more than the cap.
    #[test]
    fn a_walk_unions_one_fenced_arm_per_kind() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let any = NodePredicate::and(vec![]);

        let from_parent = Drive::between(
            any.clone(),
            ProbeNeighbour::parent(ids(&[2, 1, 2]), Edge::ALL),
            vec![],
            3,
        );
        assert_eq!(
            from_parent.fence(),
            Fence::Rows(3 * PROBE_ROLE_ROWS_PER_CAP as i64)
        );
        assert_eq!(from_parent.limit(), ReadLimit::one_more_than(3));
        let sql = walked(&from_parent, &vis);
        let fenced = format!(" LIMIT {})", 3 * PROBE_ROLE_ROWS_PER_CAP + 1);
        assert!(
            sql.starts_with("WITH probe_walk_referred AS MATERIALIZED ("),
            "{sql}"
        );
        assert!(sql.contains(", probe_walk_held AS MATERIALIZED ("), "{sql}");
        assert_eq!(sql.matches(fenced.as_str()).count(), 2, "{sql}");
        assert!(
            sql.contains(", probe_candidates AS MATERIALIZED (("),
            "{sql}"
        );
        assert!(sql.contains(") UNION ("), "{sql}");
        assert!(
            sql.contains("SELECT c.id FROM probe_candidates c LIMIT 4)"),
            "{sql}"
        );
        assert!(sql.contains("UNION ALL (SELECT 0::bigint WHERE "), "{sql}");
        assert!(!sql.contains(" WHERE (c."), "no test: {sql}");
        // The walked ids, canonical.
        let binds = sql.split("-- binds: ").nth(1).expect("binds");
        assert!(
            binds.contains("[1, 2]") && !binds.contains("[2, 1"),
            "{binds}"
        );

        let from_child = Drive::between(
            any,
            ProbeNeighbour::child(ids(&[7]), Edge::EVERY_REFERENCE),
            vec![],
            0,
        );
        let sql = walked(&from_child, &vis);
        assert!(
            sql.starts_with("WITH probe_walk_points AS MATERIALIZED ("),
            "{sql}"
        );
        assert!(
            sql.contains(", probe_walk_referring AS MATERIALIZED ("),
            "{sql}"
        );
        assert!(!sql.contains("probe_walk_holding"), "{sql}");
        // A cap of nothing still fences at one row of the cap.
        let fenced = format!(" LIMIT {})", PROBE_ROLE_ROWS_PER_CAP + 1);
        assert_eq!(sql.matches(fenced.as_str()).count(), 1, "{sql}");
        assert!(
            sql.contains("SELECT c.id FROM probe_candidates c LIMIT 1)"),
            "{sql}"
        );
    }

    /// `Test::Exists`: the neighbour's extents and one step per kind its edge
    /// accepts, ORed on a candidate; tests are ANDed.
    #[test]
    fn a_test_is_one_relation_per_kind_ored_on_a_candidate() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let drive = Drive::between(
            NodePredicate::and(vec![]),
            ProbeNeighbour::parent(ids(&[1]), Edge::HAS),
            vec![
                Test::Exists(ProbeNeighbour::child(ids(&[9, 8]), Edge::ALL)),
                Test::Exists(ProbeNeighbour::parent(ids(&[5]), Edge::EVERY_REFERENCE)),
            ],
            10,
        );
        let sql = walked(&drive, &vis);
        for step in [
            ", probe_test_0_extents AS MATERIALIZED (",
            ", probe_test_0_has AS MATERIALIZED (",
            ", probe_test_0_refs AS MATERIALIZED (",
            ", probe_test_1_extents AS MATERIALIZED (",
            ", probe_test_1_refs AS MATERIALIZED (",
        ] {
            assert!(sql.contains(step), "{step}: {sql}");
        }
        assert!(!sql.contains("probe_test_1_has"), "{sql}");
        assert!(
            sql.contains(
                "SELECT c.id FROM probe_candidates c \
                 WHERE (c.id IN (SELECT id FROM probe_test_0_has) \
                 OR c.id IN (SELECT id FROM probe_test_0_refs)) \
                 AND (c.symbol IN (SELECT symbol FROM probe_test_1_refs)) LIMIT 11"
            ),
            "{sql}"
        );
        // Only the walk is fenced.
        let fenced = format!(" LIMIT {})", 10 * PROBE_ROLE_ROWS_PER_CAP + 1);
        assert_eq!(sql.matches(fenced.as_str()).count(), 1, "{sql}");
        let binds = sql.split("-- binds: ").nth(1).expect("binds");
        assert!(binds.contains("[8, 9]") && binds.contains("[5]"), "{binds}");
    }

    /// A WALK THAT WAS CUT IS NO ANSWER.  More rows than the cap, or the
    /// overflow row of a step that ran past its fence, is `Capped`, and the
    /// rows read are dropped; otherwise they are all of them.
    #[test]
    fn a_cut_walk_is_capped_and_its_rows_dropped() {
        use super::super::relation::PROBE_OVERFLOW;
        let limit = ReadLimit::one_more_than(2);
        assert_eq!(
            ProbeOutcome::of_walk(limit, &[5, 6, 7]),
            ProbeOutcome::Capped
        );
        assert_eq!(
            ProbeOutcome::of_walk(limit, &[5, PROBE_OVERFLOW]),
            ProbeOutcome::Capped
        );
        assert_eq!(
            ProbeOutcome::of_walk(limit, &[PROBE_OVERFLOW]),
            ProbeOutcome::Capped
        );
        assert_eq!(
            ProbeOutcome::of_walk(limit, &[6, 5]),
            ProbeOutcome::Resolved(Set::canonical(SymbolInstanceId::all([5, 6])))
        );
        assert_eq!(
            ProbeOutcome::of_walk(limit, &[]),
            ProbeOutcome::Resolved(Set::canonical(Vec::new()))
        );
    }
}
