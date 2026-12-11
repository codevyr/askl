//! Probes: the reads that size a statement, or find what passes its
//! neighbours' tests, before it is read; and the asks of `which_relate`.

use super::*;

impl Index {
    /// Capped cardinality probe: fetch up to `cap + 1` instance ids
    /// matching `filter` and classify the result.
    ///
    /// This is the dynamic-cost primitive of probe-driven execution: it is
    /// an id-fetch, NOT a `COUNT(*)` — a probe that comes back at or under
    /// the cap already holds the statement's exact current-instance set
    /// ([`ProbeOutcome::Resolved`]) and never needs re-running, while a
    /// capped probe cost at most cap+1 id rows.
    ///
    /// Runs in Combined visibility through the SQL cache, mirroring
    /// [`Index::resolve_filter_to_ids`].
    ///
    /// The Resolved id set is complete, so despite the `LIMIT` the outcome
    /// is deterministic: the LIMIT only ever bites in the Capped case,
    /// whose rows are discarded.
    pub async fn probe_instance_ids(
        &self,
        filter: &NodePredicate,
        cap: usize,
        eph: &EphContext,
    ) -> Result<ProbeOutcome> {
        let _span = tracing::info_span!("probe_instance_ids", cap).entered();
        let t0 = std::time::Instant::now();

        let vis = EphVisibility::combined(eph);
        let mut query = build_current_id_query(&vis);
        if let Some(expr) = filter.compose_current(&vis) {
            query = query.filter(expr);
        }

        let limit = ReadLimit::one_more_than(cap);
        let rows: std::sync::Arc<Vec<i64>> = self
            .cached_load_limited(limit, query.limit(limit.get()))
            .await?;

        let outcome = if limit.is_cut(rows.len()) {
            ProbeOutcome::Capped
        } else {
            ProbeOutcome::Resolved(Set::canonical(SymbolInstanceId::all(rows.iter().copied())))
        };
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            rows = rows.len(),
            capped = matches!(outcome, ProbeOutcome::Capped),
            "probe completed",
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
    /// `parents` and `children` are the instances of the two statements; `want`
    /// says whose rows the answer names; `by_symbol` which of the two
    /// statements says `symbol`.  The relation is the line's (`DECISIONS.md`
    /// §4h, unit M2): a parent THING to a child's thing along containment (a
    /// containment row reaches the held instance) and to a child's symbol
    /// along a reference.  A thing is a row itself, every place of a
    /// container (read through its symbol), or, for a statement that says
    /// `symbol`, every instance of its symbol.  A parent row relates when
    /// some place of its thing holds a visible instance of a child's thing
    /// or encloses a reference to a child's symbol; a child row when some
    /// place of a parent's thing holds an instance of its thing or refers to
    /// its symbol.  So a notice counts what the line would relate.  No listing filter: the neighbour's own side read
    /// never has one, so the union the lists form does not either, and what an
    /// optional statement leaves out is absent from its rows already.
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
    ///
    /// Either side may be cut: the rows asked about are then some of their
    /// statement's, and what relates is found among those.
    pub async fn which_relate(
        &self,
        parents: &Operand<SymbolInstanceId>,
        children: &Operand<SymbolInstanceId>,
        want: AskSide,
        by_symbol: BySymbol,
        edge: Edge,
        eph: &EphContext,
    ) -> Result<Related> {
        use super::relation::PROBE_OVERFLOW;

        let canonical = |ids: &Operand<SymbolInstanceId>| {
            canonical_ids(
                match ids {
                    Operand::Whole(set) => set.ids(),
                    Operand::Cut(set) => set.legacy_cut_ids(),
                }
                .iter()
                .copied(),
            )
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
                    by_symbol,
                    AskStep::Containment,
                    RefTest::EVERY,
                    budget,
                    &vis,
                ))
                .await
                .map_err(|e| anyhow::anyhow!("Failed to ask which rows hold: {}", e))?;
            // The places of the parents' things ran past the budget: the
            // rows found are true, and not all of them.
            whole &= !rows.contains(&PROBE_OVERFLOW);
            ids.extend(rows.iter().copied().filter(|&id| id != PROBE_OVERFLOW));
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
            let had = whole;
            whole = false;
            for step in order {
                let rows: std::sync::Arc<Vec<i64>> = self
                    .cached_load(ask_statement(
                        &parents, &children, want, by_symbol, step, test, budget, &vis,
                    ))
                    .await
                    .map_err(|e| anyhow::anyhow!("Failed to ask which rows refer: {}", e))?;
                if rows.contains(&PROBE_OVERFLOW) {
                    continue;
                }
                ids.extend(rows.iter().copied());
                whole = had;
                walked = match step {
                    AskStep::ReferencesToChildren => "children",
                    _ => "parents",
                };
                break;
            }
        }
        let ids = canonical_ids(SymbolInstanceId::all(ids));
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

/// The outer query of an ask ([`ask_statement`]): raw SQL over the
/// statement's relations; one id column.
pub(super) struct ProbeSurvivors {
    pub(super) sql: String,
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

/// How many reference rows a bounded read may read per row of its cap.
///
/// The derive of children through references (`find_child_instance_ids`)
/// reads the references first, at most `cap * PROBE_ROLE_ROWS_PER_CAP`
/// rows; past that it says "capped" without looking further (see
/// `Relation::bounded`).
///
/// Ten, measured on the kernel at the default cap of 1000: reading 10,001
/// reference rows takes 40-300 ms for the hottest names there are
/// (`device`, `inode`, `NULL`, `u32`, `task_struct`), against 17 s to 60 s+
/// for reading them all.
pub const PROBE_ROLE_ROWS_PER_CAP: usize = 10;

/// Whose rows [`Index::which_relate`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskSide {
    /// The parents that refer to, or hold, one of the children.
    Parents,
    /// The children that one of the parents refers to, or holds.
    Children,
}

/// Which of the two statements [`Index::which_relate`] asks about says
/// `symbol` (`DECISIONS.md` §4h): its rows stand for their symbols, every
/// instance of which is a place of the thing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BySymbol {
    pub parents: bool,
    pub children: bool,
}

/// What [`Index::which_relate`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Related {
    /// Rows that relate (sorted).  Every one is true whatever `whole` says.
    pub ids: Vec<SymbolInstanceId>,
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
/// The spellings are those that planned well on the kernel
/// (`perf/PROBE_BASELINE.md`, "Walk and test"): each side's rows in a
/// materialised relation of their own, the one bounded read driven from an index (`to_symbol`, or
/// `(from_object, dfs_enter)`), and a plain join after it.
#[allow(clippy::too_many_arguments)]
fn ask_statement(
    parents: &[SymbolInstanceId],
    children: &[SymbolInstanceId],
    want: AskSide,
    by_symbol: BySymbol,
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
    let columns = |x: &str, marked: bool| {
        EphSqlFragment::<diesel::sql_types::BigInt>::builder()
            .sql(format!(
                "SELECT {x}.id AS id, {x}.symbol AS symbol, {x}.object_id AS object_id, \
                 {x}.dfs_enter AS dfs_enter, {x}.dfs_exit AS dfs_exit, \
                 {x}.nesting_level AS nesting_level, "
            ))
            .thing_in(x, marked)
            .sql(" AS thing")
    };
    // The parents asked about, and the places of their things (unit W2,
    // W1's point 4: a given container row stands for every place of its
    // container; unit M2: a row of a statement that says `symbol` for every
    // instance of its symbol): the given rows, and every visible place
    // (type `Containment`, a bind; any instance, marked) of each thing 0
    // among them, read through its symbol.  Bounded by the budget of the
    // references read: past it the ask is not whole.
    let given = Relation::new(
        "ask_given",
        EphSqlFragment::<diesel::sql_types::BigInt>::builder()
            .sql("SELECT x.id AS id, x.symbol AS symbol, ")
            .thing_in("x", by_symbol.parents)
            .sql(" AS thing FROM index.symbol_instances x WHERE ")
            .eph_visibility("x.layer", vis)
            .sql(" AND ")
            .in_set("x.id", &parent_set)
            .build(),
    );
    let places = columns("x", by_symbol.parents)
        .sql(" FROM index.symbol_instances x WHERE ")
        .eph_visibility("x.layer", vis)
        .sql(" AND ")
        .in_set("x.id", &parent_set)
        .sql(format!(
            " UNION SELECT p.* FROM (SELECT DISTINCT symbol FROM {} WHERE thing = 0) g \
             CROSS JOIN LATERAL (",
            given.name()
        ))
        .sql(
            "SELECT p.id AS id, p.symbol AS symbol, p.object_id AS object_id, \
             p.dfs_enter AS dfs_enter, p.dfs_exit AS dfs_exit, \
             p.nesting_level AS nesting_level, 0::bigint AS thing \
             FROM index.symbol_instances p WHERE p.symbol = g.symbol AND ",
        );
    let places = if by_symbol.parents {
        places
    } else {
        places
            .sql("p.instance_type = ")
            .instance_type(crate::symbols::InstanceType::Containment)
            .sql(" AND ")
    };
    let places = bounded(Relation::new(
        "ask_parents",
        places
            .eph_visibility("p.layer", vis)
            .sql(" OFFSET 0) p")
            .build(),
    ));
    // The children asked about, each with its thing in the child's sense.
    let children_rel = Relation::new(
        "ask_children",
        columns("y", by_symbol.children)
            .sql(" FROM index.symbol_instances y WHERE ")
            .eph_visibility("y.layer", vis)
            .sql(" AND ")
            .in_set("y.id", &child_set)
            .build(),
    );
    // A parent relates by its THING: some place of it relates (`places`,
    // the rows the step's answer names).
    let by_thing = |answer: String| -> String {
        match want {
            AskSide::Parents => format!(
                "SELECT g.id FROM {given} g WHERE (g.symbol, g.thing) IN \
                 (SELECT p.symbol, p.thing FROM {places} p WHERE p.id IN ({answer}))",
                given = given.name(),
                places = places.name(),
            ),
            AskSide::Children => answer,
        }
    };
    let mut relations = Vec::new();
    let sql = match step {
        AskStep::Containment => {
            let (steps, answer) = containment::ask_answer(
                want,
                places.name(),
                children_rel.name(),
                by_symbol.children,
                vis,
            );
            relations.extend(steps);
            by_thing(answer)
        }
        AskStep::ReferencesToChildren => {
            let points = bounded(Relation::new(
                "ask_points",
                references_to::ask_points(test, vis),
            ));
            let complete = points
                .complete_sql()
                .map(|sql| format!(" AND {sql}"))
                .unwrap_or_default();
            relations.push(points);
            by_thing(references_to::ask_answer(want, &complete))
        }
        AskStep::ReferencesInParents => {
            let inside = bounded(Relation::new(
                "ask_inside",
                references_in::ask_inside(test, vis),
            ));
            let complete = inside
                .complete_sql()
                .map(|sql| format!(" AND {sql}"))
                .unwrap_or_default();
            relations.push(inside);
            by_thing(references_in::ask_answer(want, &complete))
        }
    };
    let relations: Vec<Relation> = [given, places, children_rel]
        .into_iter()
        .chain(relations)
        .collect();
    With::new(relations, ProbeSurvivors { sql })
        .or_overflow_row(format!("{}::bigint", super::relation::PROBE_OVERFLOW))
}

/// What a capped cardinality probe learned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// At most `cap` rows exist; these are ALL of them (sorted, deduped) —
    /// the probe result IS the statement's exact current-instance set.
    Resolved(Set<SymbolInstanceId, Whole>),
    /// More than `cap` rows exist; the fetched sample was discarded.
    Capped,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_diesel::reference_test::passes;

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
        let seed = InstanceSet::Ids(SymbolInstanceId::all([1, 2]));
        let reads = |test: RefTest| -> Vec<(&'static str, String)> {
            let referred = with(
                vec![Relation::new(
                    "role",
                    references_in::role_body(&seed, test, &vis),
                )],
                "SELECT 1".to_string(),
            );
            let ask = |step: AskStep| {
                text(&ask_statement(
                    &SymbolInstanceId::all([1]),
                    &SymbolInstanceId::all([2]),
                    AskSide::Parents,
                    BySymbol::default(),
                    step,
                    test,
                    Some(10),
                    &vis,
                ))
            };
            vec![
                (
                    "the parents family and the derive of parents",
                    text(&build_parents_query(
                        (&InstanceSet::Ids(SymbolInstanceId::all([1, 2]))).into(),
                        test,
                        &vis,
                    )),
                ),
                (
                    "the children family and the derive of children",
                    text(&build_children_query(&seed, test, &vis)),
                ),
                ("what is referred to from within", referred),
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
