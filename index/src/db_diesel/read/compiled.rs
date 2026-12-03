//! A CORE COMPILED AS NESTED TESTS (unit A4; `2-algebra.md` §5, `7-ir.md`
//! §3, §4 and §10, decisions 10 to 12).
//!
//! A core is an acyclic join and its meaning is the full reduction: every
//! statement keeps exactly the rows that take part in a match of the whole
//! core.  "The reduction is compiled as nested tests from the resolved end:
//! one statement; then the rest is read top-down from the survivors"
//! (`2-algebra.md` §5).  One [`CoreRead`] is one such read: the rows of ONE
//! statement of the core (its `node`) that have a full match of every
//! statement beyond it, seen from the core's root.  The engine (`askld`,
//! `plan::compile`) issues one for the root and then one per statement,
//! outward, each from the rows the read before it kept of its neighbour
//! toward the root ([`CoreStart::From`]).
//!
//! As SQL, one read is a chain of materialised steps, set at a time:
//!
//! ```text
//! WITH core_1_candidates AS MATERIALIZED (<the statement's rows>),
//!      -- for each statement beyond it, outward: its candidates, walked
//!      -- from the candidates of the statement before it along their line
//!      -- (fenced at the walk's budget), or its ids when it was read whole
//!      core_2_walk_… AS MATERIALIZED (… LIMIT budget+1),
//!      core_2_candidates AS MATERIALIZED ((<arm>) UNION (<arm>)),
//!      …
//!      -- then inward: a statement's survivors are its candidates that
//!      -- relate to the survivors of every statement beyond it
//!      core_2_survivors AS MATERIALIZED (SELECT … FROM core_2_candidates c
//!                                       WHERE (<relates to core_3_survivors>)),
//!      core_1_survivors AS MATERIALIZED (…)
//! (SELECT c.id FROM core_1_survivors c LIMIT cap+1)
//!   UNION ALL (SELECT 0::bigint WHERE <a bounded step ran past its budget>)
//! ```
//!
//! The nested test of `7-ir.md` §3 (`semi` through a conversion) is the
//! survivors step; its depth is the statement's distance from the read's
//! own statement.  A candidates step walks from the candidates of the
//! statement nearer the root, so a test is only asked of rows that can lie
//! on a match with the read's own rows, and every walk is bounded: the
//! walk's budget (`plan::Budgets`: about 30,000 references from a target,
//! about 500,000 rows for an extent), the read's output at the request's
//! read cap.  The walks and the tests are the probe's relations
//! ([`ProbeNeighbour`]'s arms, [`relates_test`]): what a probe walks, a
//! compiled core walks; the relation's text is written once, in `sql/`.
//!
//! A CUT WALK KEEPS ITS SURVIVORS AS A LOWER BOUND (decisions 11, 12): a
//! step that ran past its budget is reported by the overflow row, and the
//! survivors are returned all the same.  Each is a true row (it has a full
//! match among the rows the walk did reach), so the answer is "at least N"
//! and never a row that lies on no match.  Where the probe's walk is no
//! answer when cut ([`Relation::complete_sql`] guards it), here nothing is
//! guarded.
//!
//! Read under the request's combined visibility, as the probes are: every
//! layered table of every step names its layers.

use super::drive::relates_test;
use super::probe::{instance_member_sql, ProbeSurvivors};
use super::*;

/// The columns every candidates and survivors step has, in this order: what
/// [`relates_test`] reads of a candidate `c`.
const ROW_COLUMNS: &str = "symbols.id AS symbol, symbol_instances.id AS id, \
     symbol_instances.object_id AS object_id, \
     symbol_instances.dfs_enter AS dfs_enter, \
     symbol_instances.dfs_exit AS dfs_exit, \
     symbol_instances.nesting_level AS nesting_level";

/// One statement of a core as a compiled read sees it: what its rows are,
/// and the statements beyond it (away from the read's own statement).
#[derive(Debug, Clone)]
pub struct CoreNode {
    /// The statement's rows: its filters, its own words, its hidden set.
    pub predicate: NodePredicate,
    /// Leave folded (macro-generated) symbols out: a statement that names
    /// nothing, in the core, without `unnest` (`DECISIONS.md` §4b).
    pub unfolded_only: bool,
    /// The statement was read whole by itself (its probe resolved): its
    /// rows are these ids, bound, and never walked to.
    pub given: Option<Vec<SymbolInstanceId>>,
    /// The lines to the statements beyond it.
    pub beyond: Vec<CoreLine>,
}

/// A line of a core, from the statement nearer the read's own to the one
/// beyond it.
#[derive(Debug, Clone)]
pub struct CoreLine {
    /// The line's edge: the child's relationship (`Statement::edge_expr`).
    pub edge: Edge,
    /// The statement beyond is the CHILD of the one nearer (its braces hold
    /// it); otherwise it is its parent.
    pub beyond_is_child: bool,
    pub node: CoreNode,
}

/// Where a compiled read's own rows come from.
#[derive(Debug, Clone)]
pub enum CoreStart {
    /// The core's root: its own rows (its ids when it was read whole).
    Root,
    /// A statement read top-down: walked from the rows the earlier read
    /// kept of its neighbour toward the root (`near`), along their line.
    From {
        near: Vec<SymbolInstanceId>,
        edge: Edge,
        /// The neighbour is the statement's parent.
        near_is_parent: bool,
    },
}

/// The budgets a compiled read's walks are bounded by (`plan::Budgets`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkBudgets {
    /// References read by a walk from a target.
    pub target_walk: u64,
    /// Rows read by an extent walk, and by a root's own rows.
    pub extent_walk: u64,
}

/// One compiled read of a core.
#[derive(Debug, Clone)]
pub struct CoreRead {
    pub start: CoreStart,
    pub node: CoreNode,
    pub budgets: WalkBudgets,
}

/// What a compiled read returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreRows {
    /// The statement's rows that lie on a full match: canonical.
    pub ids: Set<SymbolInstanceId, Whole>,
    /// A walk ran past its budget, or the rows ran past the read cap: the
    /// ids are true rows but not all of them.
    pub cut: bool,
}

/// Steps in the making, with a counter for their names.
struct Steps<'a> {
    vis: &'a EphVisibility,
    budgets: WalkBudgets,
    relations: Vec<Relation>,
    next: usize,
}

impl Steps<'_> {
    fn name(&mut self, what: &str) -> String {
        self.next += 1;
        format!("core_{}_{what}", self.next)
    }

    /// The `symbols ⋈ symbol_instances` rows of `node` that pass its
    /// predicate (and its fold rule), with the [`ROW_COLUMNS`].
    fn rows_of(&self, node: &CoreNode) -> CurrentIdQuery<'static> {
        let mut q = build_current_id_query(self.vis);
        if let Some(expr) = node.predicate.compose_current(self.vis) {
            q = q.filter(expr);
        }
        if node.unfolded_only {
            q = q.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                "NOT symbols.folded",
            ));
        }
        q
    }

    fn select_rows(
        q: CurrentIdQuery<'static>,
    ) -> Box<dyn diesel::query_builder::QueryFragment<Pg> + Send> {
        Box::new(q.select(diesel::dsl::sql::<(
            diesel::sql_types::BigInt,
            diesel::sql_types::BigInt,
            diesel::sql_types::Integer,
            diesel::sql_types::BigInt,
            diesel::sql_types::BigInt,
            diesel::sql_types::Integer,
        )>(ROW_COLUMNS)))
    }

    /// A statement's candidates when nothing is walked to it: its ids when
    /// given, else its own rows, bounded by the extent budget.
    fn own_candidates(&mut self, node: &CoreNode) -> RelationName {
        let name = self.name("candidates");
        let relation = match &node.given {
            Some(ids) => {
                let q = build_current_id_query(self.vis).filter(
                    InstanceSet::Ids(canonical_ids(ids.iter().copied()))
                        .holds("symbol_instances.id"),
                );
                Relation::new(name, Self::select_rows(q))
            }
            None => Relation::new(name, Self::select_rows(self.rows_of(node)))
                .bounded(bound(self.budgets.extent_walk)),
        };
        let out = relation.name().clone();
        self.relations.push(relation);
        out
    }

    /// The candidates of `node` reached from `seed` (the rows of the
    /// statement nearer the root) along `edge`: one bounded walk per kind of
    /// relation the edge accepts, as the probe walks them, the rows they
    /// lead to unioned.  `seed_is_parent`: the seed's statement holds this
    /// one in its braces.
    fn walked_candidates(
        &mut self,
        node: &CoreNode,
        seed: &InstanceSet,
        edge: Edge,
        seed_is_parent: bool,
    ) -> RelationName {
        if node.given.is_some() {
            // Read whole by itself: its ids, bound; the line to the seed is
            // tested from the seed's side, by the survivors step.
            return self.own_candidates(node);
        }
        let mut arms: Vec<Box<dyn diesel::query_builder::QueryFragment<Pg> + Send>> = Vec::new();
        let vis = self.vis;
        let mut walk = |steps: &mut Self, admits: String| {
            let mut arm = steps.rows_of(node);
            arm = arm.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&admits));
            arms.push(Self::select_rows(arm));
        };
        if let Some(test) = edge.refs() {
            if seed_is_parent {
                // An extent walk: the symbols referred to from within the
                // seed's instances.
                let name = self.name("walk_referred");
                let referred = Relation::new(name, references_in::role_body(seed, test, vis))
                    .bounded(bound(self.budgets.extent_walk));
                let admits = referred.name().holds("symbols.id", "symbol");
                self.relations.push(referred);
                walk(self, admits);
            } else {
                // A walk from a target: the references to the seed's
                // symbols (fenced on the references), then the declarations
                // around them, whether or not the references were all read.
                let name = self.name("walk_points");
                let points = Relation::new(name, references_to::walk_points(seed, test, vis))
                    .bounded(bound(self.budgets.target_walk));
                let name = self.name("walk_referring");
                let around = Relation::new(name, references_to::walk_referring_kept(&points, vis));
                let admits = instance_member_sql(around.name());
                self.relations.push(points);
                self.relations.push(around);
                walk(self, admits);
            }
        }
        if edge.has() {
            let name = self.name(if seed_is_parent {
                "walk_held"
            } else {
                "walk_holding"
            });
            let related = Relation::new(name, has_role_cte_body(seed, seed_is_parent, vis))
                .bounded(bound(self.budgets.extent_walk));
            let admits = instance_member_sql(related.name());
            self.relations.push(related);
            walk(self, admits);
        }
        let name = self.name("candidates");
        let candidates = Relation::new(name, relation::UnionOf::new(arms));
        let out = candidates.name().clone();
        self.relations.push(candidates);
        out
    }

    /// The survivors of `node` among its `candidates`: those that relate,
    /// along each line beyond, to a survivor of the statement there; and,
    /// for a read started from a neighbour whose own rows were given (not
    /// walked from it), to that neighbour (`near`).
    fn survivors(
        &mut self,
        node: &CoreNode,
        candidates: RelationName,
        near: Option<(&InstanceSet, Edge, bool)>,
    ) -> RelationName {
        let mut tests: Vec<String> = Vec::new();
        for line in &node.beyond {
            let seed = InstanceSet::Of(candidates.clone());
            let beyond = self.walked_candidates(&line.node, &seed, line.edge, line.beyond_is_child);
            let beyond = self.survivors(&line.node, beyond, None);
            // The statement beyond is the candidates' parent when it is not
            // their child.
            let prefix = self.name("test");
            let (steps, test) = relates_test(
                &InstanceSet::Of(beyond),
                !line.beyond_is_child,
                line.edge,
                &prefix,
                &candidates,
                self.vis,
            );
            self.relations.extend(steps);
            tests.push(test);
        }
        if let Some((seed, edge, near_is_parent)) = near {
            let prefix = self.name("test");
            let (steps, test) =
                relates_test(seed, near_is_parent, edge, &prefix, &candidates, self.vis);
            self.relations.extend(steps);
            tests.push(test);
        }
        if tests.is_empty() {
            return candidates;
        }
        let name = self.name("survivors");
        let sql = format!(
            "SELECT c.symbol AS symbol, c.id AS id, c.object_id AS object_id, \
                    c.dfs_enter AS dfs_enter, c.dfs_exit AS dfs_exit, \
                    c.nesting_level AS nesting_level \
             FROM {candidates} c WHERE {}",
            tests.join(" AND ")
        );
        let relation = Relation::new(
            name,
            EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                .sql(sql)
                .build(),
        );
        let out = relation.name().clone();
        self.relations.push(relation);
        out
    }
}

/// A budget as the relation takes it.
fn bound(rows: u64) -> i64 {
    i64::try_from(rows).unwrap_or(i64::MAX - 1)
}

impl CoreRead {
    /// The read as SQL under `vis`, its rows read to `limit`.
    pub(super) fn render(&self, vis: &EphVisibility, limit: ReadLimit) -> With<ProbeSurvivors> {
        let mut steps = Steps {
            vis,
            budgets: self.budgets,
            relations: Vec::new(),
            next: 0,
        };
        let top = match &self.start {
            CoreStart::Root => {
                let candidates = steps.own_candidates(&self.node);
                steps.survivors(&self.node, candidates, None)
            }
            CoreStart::From {
                near,
                edge,
                near_is_parent,
            } => {
                let seed = InstanceSet::Ids(canonical_ids(near.iter().copied()));
                let candidates = steps.walked_candidates(&self.node, &seed, *edge, *near_is_parent);
                // Given rows were not walked to from the neighbour: the
                // line to it is a test.
                let near_test =
                    self.node
                        .given
                        .is_some()
                        .then_some((&seed, *edge, *near_is_parent));
                steps.survivors(&self.node, candidates, near_test)
            }
        };
        let outer = ProbeSurvivors {
            sql: format!("SELECT c.id FROM {top} c LIMIT {}", limit.get()),
        };
        With::new(steps.relations, outer)
            .or_overflow_row(format!("{}::bigint", relation::PROBE_OVERFLOW))
    }

    /// The read's SQL under `eph`'s combined visibility with its binds
    /// (`diesel::debug_query`): what the plan corpus explains on dev.
    pub fn debug_sql(&self, eph: &EphContext) -> String {
        let vis = EphVisibility::combined(eph);
        format!(
            "{}",
            diesel::debug_query::<Pg, _>(&self.render(&vis, ReadLimit::of(eph)))
        )
    }
}

impl CoreRows {
    /// What the rows of a read under `limit` say.
    fn of(limit: ReadLimit, rows: &[i64]) -> Self {
        let overflow = rows.contains(&relation::PROBE_OVERFLOW);
        let ids: Vec<i64> = rows
            .iter()
            .copied()
            .filter(|id| *id != relation::PROBE_OVERFLOW)
            .collect();
        CoreRows {
            cut: overflow || limit.is_cut(ids.len()),
            ids: Set::canonical(SymbolInstanceId::all(ids)),
        }
    }
}

impl Index {
    /// One compiled read of a core ([`CoreRead`]), its rows read to the
    /// request's read cap, under the request's combined visibility.
    pub async fn read_core(&self, read: &CoreRead, eph: &EphContext) -> Result<CoreRows> {
        let _span = tracing::info_span!("read_core").entered();
        let vis = EphVisibility::combined(eph);
        let limit = ReadLimit::of(eph);
        let rows: std::sync::Arc<Vec<i64>> = self
            .cached_load_limited(limit, read.render(&vis, limit))
            .await?;
        Ok(CoreRows::of(limit, &rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_diesel::ExactNameMixin;

    fn eph() -> EphContext {
        EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 424242,
            name: "p1".to_string(),
            hash: vec![0x42; 32],
        }])
    }

    fn text<Q: diesel::query_builder::QueryFragment<Pg>>(query: &Q) -> String {
        format!("{}", diesel::debug_query::<Pg, _>(query))
    }

    fn named(name: &str) -> NodePredicate {
        NodePredicate::leaf(ExactNameMixin::new(name))
    }

    fn node(predicate: NodePredicate, beyond: Vec<CoreLine>) -> CoreNode {
        CoreNode {
            predicate,
            unfolded_only: false,
            given: None,
            beyond,
        }
    }

    const BUDGETS: WalkBudgets = WalkBudgets {
        target_walk: 30_000,
        extent_walk: 500_000,
    };

    /// `"a" { func { "b" } }` from the root `"a"`: the root's own rows
    /// bounded by the extent budget, the middle walked from them, `"b"`
    /// walked from the middle; then `"b"`'s survivors test the middle and
    /// the middle's test the root.  Nothing is guarded by a completeness
    /// test, every bounded step reports its overflow, and no order is paid.
    #[test]
    fn a_root_read_walks_outward_and_tests_inward() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let read = CoreRead {
            start: CoreStart::Root,
            node: node(
                named("a"),
                vec![CoreLine {
                    edge: Edge::EVERY_REFERENCE,
                    beyond_is_child: true,
                    node: CoreNode {
                        unfolded_only: true,
                        ..node(
                            NodePredicate::and(vec![]),
                            vec![CoreLine {
                                edge: Edge::EVERY_REFERENCE,
                                beyond_is_child: true,
                                node: node(named("b"), vec![]),
                            }],
                        )
                    },
                }],
            ),
            budgets: BUDGETS,
        };
        let sql = text(&read.render(&vis, ReadLimit::one_more_than(8)));
        assert!(
            sql.starts_with("WITH core_1_candidates AS MATERIALIZED (SELECT "),
            "{sql}"
        );
        assert!(
            sql.contains(" LIMIT 500001) "),
            "the root is bounded: {sql}"
        );
        for step in [
            ", core_2_walk_referred AS MATERIALIZED (",
            ", core_3_candidates AS MATERIALIZED ((",
            ", core_4_walk_referred AS MATERIALIZED (",
            ", core_5_candidates AS MATERIALIZED ((",
            ", core_6_test_extents AS MATERIALIZED (",
            ", core_6_test_refs AS MATERIALIZED (",
            ", core_7_survivors AS MATERIALIZED (SELECT c.symbol AS symbol",
            ", core_8_test_extents AS MATERIALIZED (",
            ", core_9_survivors AS MATERIALIZED (",
        ] {
            assert!(sql.contains(step), "{step}: {sql}");
        }
        assert!(
            sql.contains("x.id IN (SELECT id FROM core_7_survivors)"),
            "the root is tested against the middle's survivors: {sql}"
        );
        assert!(
            sql.contains("SELECT c.id FROM core_9_survivors c LIMIT 9)"),
            "{sql}"
        );
        assert!(sql.contains("UNION ALL (SELECT 0::bigint WHERE "), "{sql}");
        assert!(sql.contains("NOT symbols.folded"), "{sql}");
        assert_eq!(sql.matches("NOT symbols.folded").count(), 1, "{sql}");
        assert!(!sql.contains("<= 500000"), "nothing is guarded: {sql}");
        assert!(!sql.contains("ORDER BY"), "{sql}");
        let missing = crate::db_diesel::sql::layers_named::unnamed_layers(&sql);
        assert!(missing.is_empty(), "{missing:?}: {sql}");
    }

    /// A read from a neighbour's kept rows walks from those ids; a
    /// statement read whole by itself is not walked to but bound, and its
    /// line is a test, for the read's own statement as for one beyond it.
    #[test]
    fn a_read_from_a_neighbour_walks_from_its_ids_and_binds_what_was_whole() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let ids = |raw: &[i64]| SymbolInstanceId::all(raw.iter().copied());
        let walked = CoreRead {
            start: CoreStart::From {
                near: ids(&[3, 1, 2]),
                edge: Edge::ALL,
                near_is_parent: false,
            },
            node: node(named("a"), vec![]),
            budgets: BUDGETS,
        };
        let sql = text(&walked.render(&vis, ReadLimit::one_more_than(4)));
        assert!(
            sql.contains("core_1_walk_points AS MATERIALIZED ("),
            "{sql}"
        );
        assert!(sql.contains(" LIMIT 30001) "), "{sql}");
        assert!(
            sql.contains("core_2_walk_referring AS MATERIALIZED ("),
            "{sql}"
        );
        assert!(
            sql.contains("core_3_walk_holding AS MATERIALIZED ("),
            "{sql}"
        );
        assert!(
            sql.contains("SELECT c.id FROM core_4_candidates c LIMIT 5)"),
            "{sql}"
        );
        let binds = sql.split("-- binds: ").nth(1).expect("binds");
        assert!(binds.contains("[1, 2, 3]"), "{binds}");

        let given = CoreRead {
            start: CoreStart::From {
                near: ids(&[1]),
                edge: Edge::HAS,
                near_is_parent: true,
            },
            node: CoreNode {
                given: Some(ids(&[9, 8])),
                ..node(named("a"), vec![])
            },
            budgets: BUDGETS,
        };
        let sql = text(&given.render(&vis, ReadLimit::one_more_than(4)));
        assert!(!sql.contains("walk_"), "nothing is walked: {sql}");
        assert!(sql.contains("core_2_test_has AS MATERIALIZED ("), "{sql}");
        assert!(
            sql.ends_with("SELECT c.id FROM core_3_survivors c LIMIT 5")
                || sql.contains("SELECT c.id FROM core_3_survivors c LIMIT 5 --"),
            "{sql}"
        );
        let binds = sql.split("-- binds: ").nth(1).expect("binds");
        assert!(binds.contains("[8, 9]") && binds.contains("[1]"), "{binds}");
    }

    /// The overflow row says the read was cut and the rows it found stay;
    /// so does a read that came back with as many rows as its limit.
    #[test]
    fn a_cut_read_keeps_its_rows_as_a_lower_bound() {
        let limit = ReadLimit::one_more_than(3);
        let rows = CoreRows::of(limit, &[5, relation::PROBE_OVERFLOW, 4]);
        assert!(rows.cut);
        assert_eq!(rows.ids.ids(), SymbolInstanceId::all([4, 5]).as_slice());
        let rows = CoreRows::of(limit, &[1, 2, 3, 4]);
        assert!(rows.cut);
        assert_eq!(rows.ids.ids().len(), 4);
        let rows = CoreRows::of(limit, &[2, 1]);
        assert!(!rows.cut);
        assert_eq!(rows.ids.ids(), SymbolInstanceId::all([1, 2]).as_slice());
    }
}
