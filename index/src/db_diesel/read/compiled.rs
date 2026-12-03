//! A CORE COMPILED AS NESTED TESTS (units A4, A4b; `2-algebra.md` §5,
//! `7-ir.md` §3, §4 and §10, decisions 10 to 12).
//!
//! A core is an acyclic join and its meaning is the full reduction: every
//! statement keeps exactly the rows that take part in a match of the whole
//! core.  "The reduction is compiled as nested tests from the resolved end:
//! one statement; then the rest is read top-down from the survivors"
//! (`2-algebra.md` §5).  One [`CoreRead`] is the whole core, from its root,
//! in ONE statement: it returns every statement's rows, tagged by the
//! statement (`CoreNode::tag`).
//!
//! As SQL, a chain of materialised steps, set at a time, in three passes:
//!
//! ```text
//! WITH core_1_candidates AS MATERIALIZED (<the root's rows>),
//!      -- OUTWARD: each statement beyond, walked from the candidates of
//!      -- the statement before it along their line (fenced at the walk's
//!      -- budget), each walk keeping the pairs it found (near, far); or its
//!      -- ids when it was read whole
//!      core_2_walk_… AS MATERIALIZED (SELECT <near>, <far> … LIMIT budget+1),
//!      core_3_candidates AS MATERIALIZED ((<arm>) UNION (<arm>)),
//!      -- INWARD: a statement's survivors are its candidates with a pair to
//!      -- a survivor of every statement beyond it (a walked line), or that
//!      -- pass the test against it (a line to rows read whole)
//!      core_4_kept AS MATERIALIZED (SELECT DISTINCT … FROM core_2_walk_… w
//!                                   WHERE <far side> IN core_5_survivors),
//!      core_6_survivors AS MATERIALIZED (SELECT … FROM core_1_candidates c
//!                                       WHERE c.id IN (SELECT near FROM core_4_kept)),
//!      -- BACK OUT: the root's rows to the read cap; then each statement's
//!      -- survivors that pair with (or pass the test against) the rows kept
//!      -- of its neighbour toward the root, to the read cap
//!      core_7_out AS MATERIALIZED (SELECT … FROM core_6_survivors c LIMIT cap+1),
//!      core_8_out AS MATERIALIZED (SELECT … FROM core_5_survivors c
//!                                 WHERE (c.symbol, c.id) IN (… core_4_kept …
//!                                       WHERE near IN core_7_out) LIMIT cap+1)
//! ((SELECT 1, id FROM core_7_out) UNION ALL (SELECT 3, id FROM core_8_out))
//!   UNION ALL (SELECT 0, 0 WHERE <a bounded step ran past its budget>)
//! ```
//!
//! The inward pass is the nested test of `7-ir.md` §3; the pass back out is
//! "the rest read top-down from the survivors".  WHY PAIRS, AND WHY ONE READ
//! (A4b, measured on the kernel): A4 tested a statement's candidates back
//! against the survivors beyond it with the probe's test, made for a small
//! resolved neighbour; against a large walked set that test crossed every
//! distinct far symbol with every candidate (`mod("amdgpu") { some func }`:
//! 21.6 million index probes, 16.9 s).  The walk had already found which
//! near row each far row came from; keeping that pair makes the test a
//! semi-join on rows the walk read (the same query: 0.58 s, its extent walk
//! at the 500,000 budget is most of it).  And A4 read the core once per
//! statement, each read walking its far subtree again (`dir("/linux/mm") {
//! some func { "kfree" } }`: 0.77 s in three reads, 0.40 s in one).
//!
//! A line to a statement read whole by itself (its ids given) has no walk
//! and no pairs: it is a test both ways, [`relates`]: the probe's tests,
//! except that "encloses a reference to one of these symbols" is read from
//! the smaller side ([`references_to::smaller_side_test`]).
//!
//! Every walk is bounded (`plan::Budgets`: about 30,000 references from a
//! target, about 500,000 rows for an extent), the root's own rows too, and
//! each statement's rows are kept to the request's read cap (`LIMIT cap+1`,
//! the "+1" saying there were more).
//!
//! A CUT WALK KEEPS WHAT IT FOUND AS A LOWER BOUND (decisions 11, 12): a
//! step that ran past its budget is reported by the overflow row, and every
//! statement's rows are returned all the same, each marked cut.  Why every
//! row returned is still a row of a full match when walks are cut, with
//! pairs (the reasoning is about what a cut can remove, never add):
//!
//! 1. A walk's rows are a SUBSET of the true pairs: its `LIMIT` drops rows,
//!    and every row it keeps satisfies the relation (the join and the role's
//!    test are the relation's text, unchanged by the cut).  A candidate is
//!    admitted only by a pair the walk kept, so every candidate truly
//!    relates to some candidate of its neighbour toward the root.
//! 2. Inward, by induction from the leaves: a survivor of a statement has,
//!    for each line beyond it, a kept pair (a true relation) to a survivor
//!    there, or passes the test against that statement's survivors (tests
//!    are not cut); so the subtree beyond it has a match rooted at it.  A
//!    cut walk can only make a survivor missing, not make one wrong.
//! 3. Back out, by induction from the root: a row kept of the root is a
//!    survivor, so the whole core has a match rooted at it.  A row kept of a
//!    statement further out is a survivor (a match of its own subtree) with
//!    a true pair (or a passed test) to a kept row of its neighbour toward
//!    the root, which by induction lies on a full match; the core is a tree,
//!    so replacing that match's part beyond the line by this row and its own
//!    subtree's match gives a full match through this row.
//! 4. The read cap only drops rows of a statement's `out` step, and what is
//!    read from it outward only drops rows too: (3) holds for whatever rows
//!    `out` kept.
//!
//! So a cut read returns true rows and possibly not all of them: "at least
//! N".  Where the probe's walk is no answer when cut
//! ([`Relation::complete_sql`] guards it), here nothing is guarded.
//!
//! Read under the request's combined visibility, as the probes are: every
//! layered table of every step names its layers.

use super::probe::instance_member_sql;
use super::*;

/// The columns every candidates, survivors and out step has, in this order:
/// what a test reads of a candidate `c`.
const ROW_COLUMNS: &str = "symbols.id AS symbol, symbol_instances.id AS id, \
     symbol_instances.object_id AS object_id, \
     symbol_instances.dfs_enter AS dfs_enter, \
     symbol_instances.dfs_exit AS dfs_exit, \
     symbol_instances.nesting_level AS nesting_level";

/// [`ROW_COLUMNS`] of a step's row `c`.
const ROW_OF_C: &str = "c.symbol AS symbol, c.id AS id, c.object_id AS object_id, \
     c.dfs_enter AS dfs_enter, c.dfs_exit AS dfs_exit, c.nesting_level AS nesting_level";

/// One statement of a core as the compiled read sees it: what its rows are,
/// and the statements beyond it (away from the root).
#[derive(Debug, Clone)]
pub struct CoreNode {
    /// What the statement's rows are tagged with in the read's output (the
    /// engine's plan value of the statement; never 0, the overflow row's).
    pub tag: usize,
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

/// A line of a core, from the statement nearer the root to the one beyond
/// it.
#[derive(Debug, Clone)]
pub struct CoreLine {
    /// The line's edge: the child's relationship (`Statement::edge_expr`).
    pub edge: Edge,
    /// The statement beyond is the CHILD of the one nearer (its braces hold
    /// it); otherwise it is its parent.
    pub beyond_is_child: bool,
    pub node: CoreNode,
}

/// The budgets a compiled read's walks are bounded by (`plan::Budgets`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkBudgets {
    /// References read by a walk from a target.
    pub target_walk: u64,
    /// Rows read by an extent walk, and by a root's own rows.
    pub extent_walk: u64,
}

/// The compiled read of a core: from its root, every statement of it.
#[derive(Debug, Clone)]
pub struct CoreRead {
    pub root: CoreNode,
    pub budgets: WalkBudgets,
}

/// What the read kept of one statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreKept {
    pub tag: usize,
    /// The statement's rows that lie on a full match: canonical.
    pub ids: Set<SymbolInstanceId, Whole>,
    /// A walk ran past its budget, or the statement's rows ran past the
    /// read cap, or its neighbour toward the root was cut (its rows were
    /// read from part of that neighbour's): the ids are true rows but not
    /// necessarily all of them.
    pub cut: bool,
}

/// What a compiled read returned: each statement's kept rows, the root
/// first, then outward in the order of the tree (pre-order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreRows {
    pub kept: Vec<CoreKept>,
}

/// How a walked line keeps its pairs: which columns are the near side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PairKind {
    /// An extent walk (`(near, symbol)`): the near instance holds a
    /// reference to the far SYMBOL.
    Referred,
    /// A walk from a target (`(near_symbol, symbol, id)`): the far instance
    /// holds a reference to the near SYMBOL.
    Referring,
    /// Containment either way (`(near, symbol, id)`): instance to instance.
    Contained,
}

impl PairKind {
    /// The pairs of `walk` whose far side is a row of `survivors`.
    fn kept(self, walk: &RelationName, survivors: &RelationName) -> String {
        match self {
            PairKind::Referred => format!(
                "SELECT DISTINCT w.near AS near, w.symbol AS symbol FROM {walk} w \
                 WHERE w.symbol IN (SELECT symbol FROM {survivors})"
            ),
            PairKind::Referring => format!(
                "SELECT DISTINCT w.near_symbol AS near_symbol, w.symbol AS symbol, w.id AS id \
                 FROM {walk} w WHERE (w.symbol, w.id) IN (SELECT symbol, id FROM {survivors})"
            ),
            PairKind::Contained => format!(
                "SELECT DISTINCT w.near AS near, w.symbol AS symbol, w.id AS id \
                 FROM {walk} w WHERE (w.symbol, w.id) IN (SELECT symbol, id FROM {survivors})"
            ),
        }
    }

    /// Inward: the near row `c` has a kept pair.
    fn near_has_pair(self, kept: &RelationName) -> String {
        match self {
            PairKind::Referred | PairKind::Contained => {
                format!("c.id IN (SELECT near FROM {kept})")
            }
            PairKind::Referring => format!("c.symbol IN (SELECT near_symbol FROM {kept})"),
        }
    }

    /// Back out: the far row `c` has a kept pair whose near side is a row of
    /// `out` (the rows kept of the neighbour toward the root).
    fn far_pairs_with(self, kept: &RelationName, out: &RelationName) -> String {
        match self {
            PairKind::Referred => format!(
                "c.symbol IN (SELECT w.symbol FROM {kept} w WHERE w.near IN (SELECT id FROM {out}))"
            ),
            PairKind::Referring => format!(
                "(c.symbol, c.id) IN (SELECT w.symbol, w.id FROM {kept} w \
                 WHERE w.near_symbol IN (SELECT symbol FROM {out}))"
            ),
            PairKind::Contained => format!(
                "(c.symbol, c.id) IN (SELECT w.symbol, w.id FROM {kept} w \
                 WHERE w.near IN (SELECT id FROM {out}))"
            ),
        }
    }
}

/// How a line was read inward, for the pass back out.
enum LineRead {
    /// Walked: its kept pairs, one per kind of relation the edge accepts.
    Walked(Vec<(PairKind, RelationName)>),
    /// The statement beyond was read whole: a test.
    Given,
}

/// A statement as the inward pass left it: its survivors, and its lines.
struct Inward {
    tag: usize,
    survivors: RelationName,
    lines: Vec<(Edge, bool, LineRead, Inward)>,
}

/// The compiled test "relates to `seed` along `edge`" of the rows of
/// `candidates`, as relations and a condition on `c`: the probe's tests
/// (`relates_test`), except the arm "encloses a reference to one of the
/// seed's symbols", read from the smaller side.  `parent_side`: the seed is
/// the candidates' parent.
fn relates(
    seed: &InstanceSet,
    parent_side: bool,
    edge: Edge,
    prefix: &str,
    candidates: &RelationName,
    vis: &EphVisibility,
) -> (Vec<Relation>, String) {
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
            .in_set("x.id", seed)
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
    match (edge.refs(), parent_side) {
        (Some(test), true) => {
            let referred = Relation::new(
                format!("{prefix}_refs"),
                references_in::lateral_test(candidates, &extents_name, test, vis),
            );
            tests.push(referred.name().holds("c.symbol", "symbol"));
            relations.push(referred);
        }
        (Some(test), false) => {
            let steps =
                references_to::smaller_side_test(prefix, candidates, &extents_name, test, vis);
            let refers = steps.last().expect("a test step").name().clone();
            tests.push(refers.holds("c.id", "id"));
            relations.extend(steps);
        }
        (None, _) => {}
    }
    (relations, format!("({})", tests.join(" OR ")))
}

/// Steps in the making, with a counter for their names.
struct Steps<'a> {
    vis: &'a EphVisibility,
    budgets: WalkBudgets,
    limit: ReadLimit,
    relations: Vec<Relation>,
    next: usize,
}

impl Steps<'_> {
    fn name(&mut self, what: &str) -> String {
        self.next += 1;
        format!("core_{}_{what}", self.next)
    }

    fn push(&mut self, relation: Relation) -> RelationName {
        let out = relation.name().clone();
        self.relations.push(relation);
        out
    }

    /// A raw step over the read's own relations.
    fn raw(&mut self, what: &str, sql: String) -> RelationName {
        let name = self.name(what);
        self.push(Relation::new(
            name,
            EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                .sql(sql)
                .build(),
        ))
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
        self.push(relation)
    }

    /// The candidates of `node` reached from `seed_rows` (the candidates of
    /// the statement nearer the root, a step of this read) along `edge`: one
    /// bounded walk per kind of relation the edge accepts, each keeping its
    /// pairs, the rows they lead to unioned.  `seed_is_parent`: the seed's
    /// statement holds this one in its braces.
    fn walked_candidates(
        &mut self,
        node: &CoreNode,
        seed_rows: &RelationName,
        edge: Edge,
        seed_is_parent: bool,
    ) -> (RelationName, Vec<(PairKind, RelationName)>) {
        let mut arms: Vec<Box<dyn diesel::query_builder::QueryFragment<Pg> + Send>> = Vec::new();
        let mut walks = Vec::new();
        let vis = self.vis;
        let seed = &InstanceSet::Of(seed_rows.clone());
        if let Some(test) = edge.refs() {
            if seed_is_parent {
                // An extent walk: the symbols referred to from within the
                // seed's instances, each with the instance it is in.
                let name = self.name("walk_referred");
                let referred =
                    Relation::new(name, references_in::walk_referred_pairs(seed, test, vis))
                        .bounded(bound(self.budgets.extent_walk));
                let admits = referred.name().holds("symbols.id", "symbol");
                walks.push((PairKind::Referred, self.push(referred)));
                arms.push(Self::select_rows(
                    self.rows_of(node)
                        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&admits)),
                ));
            } else {
                // A walk from a target: the references to the seed's
                // symbols (fenced on the references), then the declarations
                // around them, whether or not the references were all read,
                // each with the symbol its reference names.
                let name = self.name("walk_points");
                let points =
                    Relation::new(name, references_to::walk_points_paired(seed, test, vis))
                        .bounded(bound(self.budgets.target_walk));
                let name = self.name("walk_referring");
                let around =
                    Relation::new(name, references_to::walk_referring_paired(&points, vis));
                let admits = instance_member_sql(around.name());
                self.push(points);
                walks.push((PairKind::Referring, self.push(around)));
                arms.push(Self::select_rows(
                    self.rows_of(node)
                        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&admits)),
                ));
            }
        }
        if edge.has() {
            let name = self.name(if seed_is_parent {
                "walk_held"
            } else {
                "walk_holding"
            });
            let related = Relation::new(
                name,
                containment::has_pairs_from_rows(seed_rows, seed_is_parent, vis),
            )
            .bounded(bound(self.budgets.extent_walk));
            let admits = instance_member_sql(related.name());
            walks.push((PairKind::Contained, self.push(related)));
            arms.push(Self::select_rows(
                self.rows_of(node)
                    .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&admits)),
            ));
        }
        let name = self.name("candidates");
        let candidates = self.push(Relation::new(name, relation::UnionOf::new(arms)));
        (candidates, walks)
    }

    /// INWARD: the survivors of `node` among its `candidates`: those with a
    /// kept pair to a survivor beyond each walked line, and that pass the
    /// test against the survivors beyond each line to rows read whole.
    fn inward(&mut self, node: &CoreNode, candidates: RelationName) -> Inward {
        let mut tests: Vec<String> = Vec::new();
        let mut lines = Vec::new();
        for line in &node.beyond {
            if line.node.given.is_some() {
                // Read whole by itself: its ids, bound; the line is a test.
                let beyond = self.own_candidates(&line.node);
                let beyond = self.inward(&line.node, beyond);
                let prefix = self.name("test");
                let (steps, test) = relates(
                    &InstanceSet::Of(beyond.survivors.clone()),
                    !line.beyond_is_child,
                    line.edge,
                    &prefix,
                    &candidates,
                    self.vis,
                );
                self.relations.extend(steps);
                tests.push(test);
                lines.push((line.edge, line.beyond_is_child, LineRead::Given, beyond));
            } else {
                let (beyond, walks) = self.walked_candidates(
                    &line.node,
                    &candidates,
                    line.edge,
                    line.beyond_is_child,
                );
                let beyond = self.inward(&line.node, beyond);
                let mut kept = Vec::new();
                let mut any = Vec::new();
                for (kind, walk) in walks {
                    let pairs = self.raw("kept", kind.kept(&walk, &beyond.survivors));
                    any.push(kind.near_has_pair(&pairs));
                    kept.push((kind, pairs));
                }
                tests.push(format!("({})", any.join(" OR ")));
                lines.push((
                    line.edge,
                    line.beyond_is_child,
                    LineRead::Walked(kept),
                    beyond,
                ));
            }
        }
        let survivors = if tests.is_empty() {
            candidates
        } else {
            self.raw(
                "survivors",
                format!(
                    "SELECT {ROW_OF_C} FROM {candidates} c WHERE {}",
                    tests.join(" AND ")
                ),
            )
        };
        Inward {
            tag: node.tag,
            survivors,
            lines,
        }
    }

    /// BACK OUT: the rows kept of each statement beyond `near`, whose rows
    /// kept are `out`: its survivors that pair with (or pass the test
    /// against) them, to the read cap.  Pushes `(tag, out)` in pre-order.
    fn outward(&mut self, near: Inward, out: RelationName, kept: &mut Vec<(usize, RelationName)>) {
        kept.push((near.tag, out.clone()));
        for (edge, beyond_is_child, read, beyond) in near.lines {
            let test = match read {
                LineRead::Walked(pairs) => {
                    let any: Vec<String> = pairs
                        .iter()
                        .map(|(kind, pairs)| kind.far_pairs_with(pairs, &out))
                        .collect();
                    format!("({})", any.join(" OR "))
                }
                LineRead::Given => {
                    // The near statement is the parent when the one beyond
                    // is its child.
                    let prefix = self.name("test");
                    let (steps, test) = relates(
                        &InstanceSet::Of(out.clone()),
                        beyond_is_child,
                        edge,
                        &prefix,
                        &beyond.survivors,
                        self.vis,
                    );
                    self.relations.extend(steps);
                    test
                }
            };
            let beyond_out = self.raw(
                "out",
                format!(
                    "SELECT {ROW_OF_C} FROM {} c WHERE {test} LIMIT {}",
                    beyond.survivors,
                    self.limit.get()
                ),
            );
            self.outward(beyond, beyond_out, kept);
        }
    }
}

/// A budget as the relation takes it.
fn bound(rows: u64) -> i64 {
    i64::try_from(rows).unwrap_or(i64::MAX - 1)
}

/// The outer query of a compiled read: `(statement tag, id)` rows.
pub(super) struct CoreOut {
    sql: String,
}

impl diesel::query_builder::QueryId for CoreOut {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl diesel::query_builder::Query for CoreOut {
    type SqlType = (diesel::sql_types::BigInt, diesel::sql_types::BigInt);
}

impl diesel::query_builder::QueryFragment<Pg> for CoreOut {
    fn walk_ast<'b>(
        &'b self,
        mut out: diesel::query_builder::AstPass<'_, 'b, Pg>,
    ) -> diesel::QueryResult<()> {
        out.push_sql(&self.sql);
        Ok(())
    }
}

impl CoreRead {
    /// The read as SQL under `vis`, each statement's rows read to `limit`.
    pub(super) fn render(&self, vis: &EphVisibility, limit: ReadLimit) -> With<CoreOut> {
        let mut steps = Steps {
            vis,
            budgets: self.budgets,
            limit,
            relations: Vec::new(),
            next: 0,
        };
        let candidates = steps.own_candidates(&self.root);
        let root = steps.inward(&self.root, candidates);
        let root_out = steps.raw(
            "out",
            format!(
                "SELECT {ROW_OF_C} FROM {} c LIMIT {}",
                root.survivors,
                limit.get()
            ),
        );
        let mut kept = Vec::new();
        steps.outward(root, root_out, &mut kept);
        let sql = kept
            .iter()
            .map(|(tag, out)| {
                format!("(SELECT {tag}::bigint AS statement, c.id AS id FROM {out} c)")
            })
            .collect::<Vec<_>>()
            .join(" UNION ALL ");
        With::new(steps.relations, CoreOut { sql })
            .or_overflow_row(format!("0::bigint, {}::bigint", relation::PROBE_OVERFLOW))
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
    /// What the `(tag, id)` rows of `read` under `limit` say: each
    /// statement's ids, and whether they are a lower bound.
    fn of(read: &CoreRead, limit: ReadLimit, rows: &[(i64, i64)]) -> Self {
        let overflow = rows.iter().any(|(tag, _)| *tag == 0);
        let mut by_tag: HashMap<usize, Vec<i64>> = HashMap::new();
        for (tag, id) in rows {
            if *tag != 0 {
                by_tag.entry(*tag as usize).or_default().push(*id);
            }
        }
        let mut kept = Vec::new();
        fn walk(
            node: &CoreNode,
            near_cut: bool,
            overflow: bool,
            limit: ReadLimit,
            by_tag: &mut HashMap<usize, Vec<i64>>,
            kept: &mut Vec<CoreKept>,
        ) {
            let ids = by_tag.remove(&node.tag).unwrap_or_default();
            let cut = overflow || near_cut || limit.is_cut(ids.len());
            kept.push(CoreKept {
                tag: node.tag,
                ids: Set::canonical(SymbolInstanceId::all(ids)),
                cut,
            });
            for line in &node.beyond {
                walk(&line.node, cut, overflow, limit, by_tag, kept);
            }
        }
        walk(&read.root, false, overflow, limit, &mut by_tag, &mut kept);
        CoreRows { kept }
    }
}

impl Index {
    /// The compiled read of a core ([`CoreRead`]), each statement's rows read
    /// to the request's read cap, under the request's combined visibility.
    pub async fn read_core(&self, read: &CoreRead, eph: &EphContext) -> Result<CoreRows> {
        let _span = tracing::info_span!("read_core").entered();
        let vis = EphVisibility::combined(eph);
        let limit = ReadLimit::of(eph);
        // Loaded without a traced limit: the read has one `LIMIT` per
        // statement, not one for its rows, and a trace that compared the
        // rows of every statement together with one statement's limit would
        // call a whole read cut.  Each statement's cut is in `CoreRows`.
        let rows: std::sync::Arc<Vec<(i64, i64)>> =
            self.cached_load(read.render(&vis, limit)).await?;
        Ok(CoreRows::of(read, limit, &rows))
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

    fn node(tag: usize, predicate: NodePredicate, beyond: Vec<CoreLine>) -> CoreNode {
        CoreNode {
            tag,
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

    fn ids(raw: &[i64]) -> Vec<SymbolInstanceId> {
        SymbolInstanceId::all(raw.iter().copied())
    }

    /// `"a" { func { "b" } }` from the root `"a"`: the root's own rows
    /// bounded by the extent budget, the middle walked from them, `"b"`
    /// walked from the middle, every walk keeping its pairs; inward, each
    /// statement keeps the candidates with a pair to a survivor beyond (no
    /// test back against a walked set); back out, each statement's
    /// survivors that pair with the rows kept of its neighbour, to the read
    /// cap; one output, tagged by statement.  Nothing is guarded by a
    /// completeness test, every bounded step reports its overflow, and no
    /// order is paid.
    #[test]
    fn a_core_is_one_read_that_keeps_the_pairs_of_its_walks() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let read = CoreRead {
            root: node(
                1,
                named("a"),
                vec![CoreLine {
                    edge: Edge::EVERY_REFERENCE,
                    beyond_is_child: true,
                    node: CoreNode {
                        unfolded_only: true,
                        ..node(
                            2,
                            NodePredicate::and(vec![]),
                            vec![CoreLine {
                                edge: Edge::EVERY_REFERENCE,
                                beyond_is_child: true,
                                node: node(3, named("b"), vec![]),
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
            ", core_2_walk_referred AS MATERIALIZED (SELECT pd.id AS near, sr.to_symbol AS symbol ",
            ", core_3_candidates AS MATERIALIZED ((",
            ", core_4_walk_referred AS MATERIALIZED (SELECT pd.id AS near, ",
            ", core_5_candidates AS MATERIALIZED ((",
            ", core_6_kept AS MATERIALIZED (SELECT DISTINCT w.near AS near, w.symbol AS symbol \
               FROM core_4_walk_referred w WHERE w.symbol IN (SELECT symbol FROM core_5_candidates))",
            ", core_7_survivors AS MATERIALIZED (SELECT c.symbol AS symbol, c.id AS id, \
               c.object_id AS object_id, c.dfs_enter AS dfs_enter, c.dfs_exit AS dfs_exit, \
               c.nesting_level AS nesting_level FROM core_3_candidates c \
               WHERE (c.id IN (SELECT near FROM core_6_kept)))",
            ", core_8_kept AS MATERIALIZED (SELECT DISTINCT w.near AS near, w.symbol AS symbol \
               FROM core_2_walk_referred w WHERE w.symbol IN (SELECT symbol FROM core_7_survivors))",
            ", core_9_survivors AS MATERIALIZED (",
            ", core_10_out AS MATERIALIZED (SELECT c.symbol AS symbol, c.id AS id, \
               c.object_id AS object_id, c.dfs_enter AS dfs_enter, c.dfs_exit AS dfs_exit, \
               c.nesting_level AS nesting_level FROM core_9_survivors c LIMIT 9)",
            "FROM core_7_survivors c WHERE (c.symbol IN (SELECT w.symbol FROM core_8_kept w \
               WHERE w.near IN (SELECT id FROM core_10_out))) LIMIT 9)",
            "FROM core_5_candidates c WHERE (c.symbol IN (SELECT w.symbol FROM core_6_kept w \
               WHERE w.near IN (SELECT id FROM core_11_out))) LIMIT 9)",
            "((SELECT 1::bigint AS statement, c.id AS id FROM core_10_out c) \
               UNION ALL (SELECT 2::bigint AS statement, c.id AS id FROM core_11_out c) \
               UNION ALL (SELECT 3::bigint AS statement, c.id AS id FROM core_12_out c)) \
               UNION ALL (SELECT 0::bigint, 0::bigint WHERE ",
        ] {
            let step = step.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(sql.contains(&step), "{step}: {sql}");
        }
        assert!(
            !sql.contains("LATERAL") && !sql.contains("_test_"),
            "no line is tested back against a walked set: {sql}"
        );
        assert_eq!(sql.matches("NOT symbols.folded").count(), 1, "{sql}");
        assert!(!sql.contains("<= 500000"), "nothing is guarded: {sql}");
        assert!(!sql.contains("ORDER BY"), "{sql}");
        let missing = crate::db_diesel::sql::layers_named::unnamed_layers(&sql);
        assert!(missing.is_empty(), "{missing:?}: {sql}");
    }

    /// A statement read whole by itself is not walked to but bound, and its
    /// line is a test both ways: inward the nearer statement's candidates
    /// against it, back out it against the rows kept of the nearer one.
    /// "Encloses a reference to one of these symbols" is read from the
    /// smaller side; a walk from a target keeps the symbol its reference
    /// names, a walk along containment the instance it started from.
    #[test]
    fn a_line_to_rows_read_whole_is_a_test_both_ways() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let read = CoreRead {
            root: CoreNode {
                given: Some(ids(&[3, 1, 2])),
                ..node(
                    1,
                    named("a"),
                    vec![CoreLine {
                        edge: Edge::ALL,
                        beyond_is_child: false,
                        node: node(
                            2,
                            NodePredicate::and(vec![]),
                            vec![CoreLine {
                                edge: Edge::ALL,
                                beyond_is_child: false,
                                node: CoreNode {
                                    given: Some(ids(&[9, 8])),
                                    ..node(3, named("b"), vec![])
                                },
                            }],
                        ),
                    }],
                )
            },
            budgets: BUDGETS,
        };
        let sql = text(&read.render(&vis, ReadLimit::one_more_than(4)));
        let holding = format!(
            "{} JOIN index.symbols os ON os.id = o.symbol WHERE ",
            crate::db_diesel::fragments::contains("o", "c")
        );
        assert!(sql.contains(&holding), "{holding}: {sql}");
        for step in [
            "core_2_walk_points AS MATERIALIZED (SELECT sr.to_symbol AS near_symbol, ",
            " LIMIT 30001) ",
            "core_3_walk_referring AS MATERIALIZED (SELECT pt.near_symbol AS near_symbol, \
               pd.symbol AS symbol, pd.id AS id FROM core_2_walk_points pt ",
            // Containment walked from the step's own columns (A4d).
            "core_4_walk_holding AS MATERIALIZED (SELECT c.id AS near, o.symbol AS symbol, \
               o.id AS id FROM core_1_candidates c JOIN index.symbol_instances o \
               ON o.object_id = c.object_id AND ",
            // Inward: the middle's candidates against `b`, which is their
            // parent: the probe's tests.
            "core_7_test_extents AS MATERIALIZED (",
            "core_7_test_has AS MATERIALIZED (",
            "core_7_test_refs AS MATERIALIZED (SELECT d.symbol AS symbol ",
            // The root against the middle by the pairs.
            "WHERE (c.symbol IN (SELECT near_symbol FROM core_9_kept) \
               OR c.id IN (SELECT near FROM core_10_kept))",
            // Back out: `b` against the rows kept of the middle, its child:
            // the smaller side.
            "core_14_test_probes AS MATERIALIZED (SELECT (SELECT count(*) FROM core_6_candidates) \
               * (SELECT count(DISTINCT symbol) FROM core_14_test_extents) AS probes)",
            "core_14_test_visits AS MATERIALIZED (SELECT count(*) AS refs FROM (SELECT 1 ",
            "LIMIT (SELECT probes FROM core_14_test_probes) + 1) x)",
            "core_14_test_refs AS MATERIALIZED ((SELECT c.id AS id FROM \
               (SELECT DISTINCT symbol FROM core_14_test_extents) n \
               JOIN index.symbol_refs sr ON sr.to_symbol = n.symbol JOIN core_6_candidates c ON ",
            "WHERE NOT ((SELECT refs FROM core_14_test_visits) <= (SELECT probes FROM core_14_test_probes))))",
        ] {
            let step = step.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(sql.contains(&step), "{step}: {sql}");
        }
        let binds = sql.split("-- binds: ").nth(1).expect("binds");
        assert!(
            binds.contains("[1, 2, 3]") && binds.contains("[8, 9]"),
            "{binds}"
        );
        assert!(!sql.contains("ORDER BY"), "{sql}");
        let missing = crate::db_diesel::sql::layers_named::unnamed_layers(&sql);
        assert!(missing.is_empty(), "{missing:?}: {sql}");
    }

    /// The overflow row cuts every statement and their rows stay; a
    /// statement that came back with as many rows as its limit is cut, and
    /// so is every statement read back out from it, not its siblings.
    #[test]
    fn a_cut_read_keeps_its_rows_as_a_lower_bound() {
        let leaf = |tag| node(tag, named("x"), vec![]);
        let line = |n| CoreLine {
            edge: Edge::ALL,
            beyond_is_child: true,
            node: n,
        };
        // 1 { 2 { 3 } ; 4 }
        let read = CoreRead {
            root: node(
                1,
                named("x"),
                vec![
                    line(node(2, named("x"), vec![line(leaf(3))])),
                    line(leaf(4)),
                ],
            ),
            budgets: BUDGETS,
        };
        let limit = ReadLimit::one_more_than(2);
        let cuts = |rows: &[(i64, i64)]| {
            CoreRows::of(&read, limit, rows)
                .kept
                .iter()
                .map(|k| (k.tag, k.ids.ids().len(), k.cut))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            cuts(&[(1, 5), (2, 6), (3, 7), (4, 8)]),
            vec![(1, 1, false), (2, 1, false), (3, 1, false), (4, 1, false)]
        );
        assert_eq!(
            cuts(&[(1, 5), (2, 6), (2, 9), (2, 10), (3, 7), (4, 8)]),
            vec![(1, 1, false), (2, 3, true), (3, 1, true), (4, 1, false)]
        );
        assert_eq!(
            cuts(&[(1, 5), (0, relation::PROBE_OVERFLOW), (4, 8)]),
            vec![(1, 1, true), (2, 0, true), (3, 0, true), (4, 1, true)]
        );
    }
}
