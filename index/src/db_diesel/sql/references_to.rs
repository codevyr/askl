//! REFERENCES TO: who refers to these symbols, and the declaration each
//! reference sits in.
//!
//! The given side is a set of instances `S`; a reference names a symbol, not
//! one of its instances, so what is read is the references to the SYMBOLS of
//! `S` ("targets the symbols of S"), and what comes out is the declarations
//! around them ([`enclosing_join`], [`sits_in`]).
//!
//! Every read that walks this relation is here, side by side, each a
//! hand-built variant whose text is part of its plan and of its SQL-cache
//! key.  A variant's text does not change in a refactoring step: the hints
//! below were measured on the kernel and the suite cannot see them.
//!
//! | Variant | For | Hint, and why |
//! |---|---|---|
//! | [`build_parents_query`] | the parents family (`select_parents`) and the derive of parents (`find_parent_instance_ids`) | the target as an index condition ([`Hint::Index`]): it drives `symbol_refs_to_symbol_idx` from the source symbols, 933 ms to 10 ms when introduced.  The family binds the symbols of the rows it holds ([`Targets::Symbols`]), so the planner sees a hot target: the references to `kfree` from the 829 declarations of `bt-bmc.c` 140 ms to 2 ms, `mod("amdgpu") { "u32" }` 142 to 2 ms.  The derive of parents holds ids only and names them ([`Targets::Instances`]): bound, its typed reads planned worse (`dir { "kfree" }` 7 to 55 ms, `data { "mutex" }` 114 to 614 ms; the underestimate there lets a `LIMIT` stop early) |
//! | [`refs_parents_of_expr`] | scope resolution (`resolve_filter_to_ids`): the instances that refer to the children | the target as a JOIN of the instances (`si.symbol = sr.to_symbol`), not the semi-join; a pre-filter that reads no test; no measured reason recorded |
//! | [`role_body`] | the probe's `RefsParentsOf` role | the instances named ([`Targets::Instances`]): bound symbols measured no better (`{ "inode" }` 28 to 47 ms); a semi-join, not a join (a symbol with sixty instances is one thing referred to: `struct task_struct`); MATERIALIZED: as an IN-subquery one probe inside `mod("amdgpu") { macro { func } }` took 11,153 ms to return 0 rows |
//! | [`walk_points`], [`walk_referring`] | the probe's walk from a child neighbour (`Index::drive`) | the instances named, as in the role (bound: 214 ms either way for `mod("amdgpu") { { "spinlock_t" } }`, whose time is the candidates and the lateral test); the budget is on the references read, before they fan out into the declarations around them (`spinlock_t`: 5,001 references, 21,044 pairs) |
//! | [`walk_points_paired`], [`walk_referring_paired`] | a compiled core's walk from a target (`read/compiled.rs`) | the walk's text with the symbol each reference names kept beside the declaration it sits in; the declarations read whether or not the points were all read (a cut walk keeps a lower bound, decision 12) |
//! | [`smaller_side_test`] | a compiled core's test of candidates against a statement whose rows are known | the references counted first, bounded at the per-row probes, and the side with fewer rows visited: per-row probes 0.55 s against 3 ms for the references (`mod("amdgpu")` against 820 kept functions), the references 49 ms against 5 ms for the probes (`u32`) (kernel, A4b) |
//! | [`lateral_test`] | the probe's test of candidates against a child neighbour | per candidate and symbol, `LATERAL (… LIMIT 1)`: a plain `EXISTS` hashed every reference the neighbour makes (823,002 for a module), and a lateral over the base tables took 6.5 s for a question this shape answers in 0.1 s |
//! | [`ask_points`], [`ask_answer`] | `which_relate`, read from the children | the target as a semi-join on a relation of the statement (`… IN (SELECT DISTINCT symbol FROM ask_children)`), no instance table; 167,488 references to the 129 symbols between `mod("amdgpu")` and `spinlock_t` in 70 ms |
//!
//! The admission test of the role and of the walk, the `(symbols.id,
//! symbol_instances.id)` pair (76 s with the ids apart), is the probe's
//! (`read/probe.rs`, `instance_member_sql`): containment admits by it too.
//!
//! The agreement test (`tests` below) runs every variant on one fixture and
//! checks that they answer the same declarations wherever their domains
//! overlap.

use diesel::pg::Pg;
use diesel::prelude::*;

use super::fragments::{
    enclosing_join, parent_decls_hold_the_reference, parent_decls_on, sits_in, Hint, RefRow,
};
use super::mixins::{
    EphSqlFragment, EphVisibility, ParentsQuery, PARENT_DECLS_ALIAS, PARENT_SYMBOLS_ALIAS,
};
use super::reference_test::{and_passes, under_test};
use super::relation::{InstanceSet, Relation, RelationName, Targets};
use super::AskSide;
use crate::edge::RefTest;
use crate::models_diesel::SymbolRef;

pub(crate) fn build_parents_query(
    targets: Targets<'_>,
    test: RefTest,
    vis: &EphVisibility,
) -> ParentsQuery<'static> {
    use crate::schema_diesel::*;
    use diesel::sql_types::Bool;

    let parent_decls = PARENT_DECLS_ALIAS;
    let parent_symbols = PARENT_SYMBOLS_ALIAS;

    // This is now the ONLY thing tying the references to the caller's
    // instances: the query no longer joins the referenced symbol's own rows,
    // so `to_symbol ∈ symbols(targets)` is load bearing rather than the
    // redundant planner hint it used to be.  It keeps that role too — it is
    // what lets the plan reach `symbol_refs` by its target (measured 933ms →
    // 10ms when it was introduced).  The parents family binds the symbols
    // of the rows it holds; the derive of parents names its instances (see
    // the table above).
    let to_symbol_probe = EphSqlFragment::<Bool>::builder()
        .targets_symbols_of("symbol_refs", "si2", targets, vis, Hint::Index)
        .build();

    let query = symbol_refs::dsl::symbol_refs
        .inner_join(parent_decls.on(parent_decls_on()))
        .inner_join(
            parent_symbols.on(parent_symbols
                .field(symbols::dsl::id)
                .eq(parent_decls.field(symbol_instances::dsl::symbol))),
        )
        // Descendants by DFS interval rather than by range containment: the
        // ranges cannot order what a macro generates, since it all shares one
        // extent.  Both sides are already pinned to the same object above, and
        // the numbering is per object.
        .filter(parent_decls_hold_the_reference())
        .filter(to_symbol_probe)
        // The layers of the canonical and aliased tables, rendered by the
        // partition token; each is a member, as is `si2` above.  The
        // referenced symbol's own rows are not read here: `to_symbol_probe`
        // resolves it through `source_ids`, whose instances passed this same
        // predicate in `select_current`.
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

/// REFS semi-join: rows whose instance is a PARENT (caller) of any of the
/// given child instances.  Used by scope resolution; a pre-filter, as
/// [`refs_children_of_expr`] is.
///
/// [`refs_children_of_expr`]: super::references_in::refs_children_of_expr
pub(crate) fn refs_parents_of_expr(
    children: &InstanceSet,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::Bool> {
    EphSqlFragment::<diesel::sql_types::Bool>::builder()
        .sql(format!(
            "symbol_instances.id IN (\
                SELECT pd.id FROM index.symbol_refs sr {} \
                JOIN index.symbol_instances si ON si.symbol = sr.to_symbol \
                WHERE ",
            enclosing_join(RefRow::stored("sr"), "index.symbol_instances", "pd")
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

/// The probe's `RefsParentsOf` role as the body of a relation: the
/// instances that enclose a reference to any of `seed`'s symbols, as
/// `(symbol, id)` (`refs_role_cte_body` in `read/probe.rs` says why it is a
/// relation of its own).
pub(crate) fn role_body(
    seed: &InstanceSet,
    test: RefTest,
    vis: &EphVisibility,
) -> Box<dyn diesel::query_builder::QueryFragment<Pg> + Send> {
    let builder = EphSqlFragment::<diesel::sql_types::BigInt>::builder();
    // The referenced symbols are a semi-join, not a join: a symbol with
    // sixty instances is still one thing referred to, and joining its
    // instances repeated every reference sixty times (`struct
    // task_struct`).  `build_parents_query` binds the same way, for the
    // same reason.
    Box::new(
        builder
            .sql(format!(
                "SELECT pd.symbol AS symbol, pd.id AS id FROM index.symbol_refs sr {} WHERE ",
                enclosing_join(RefRow::stored("sr"), "index.symbol_instances", "pd")
            ))
            .eph_visibility("sr.layer", vis)
            .sql(" AND ")
            .eph_visibility("pd.layer", vis)
            .sql(" AND ")
            .targets_symbols_of("sr", "si", seed.into(), vis, Hint::Index)
            .sql(and_passes("sr", test))
            .build(),
    )
}

/// The first step of the probe's walk from a child neighbour: the
/// references to the symbols of `seed` that `test` admits, as points
/// `(object_id, dfs_enter, relation, nesting_level)`.  The walk's budget is
/// on these rows (see `ProbeNeighbour::walk`).
pub(crate) fn walk_points(
    seed: &InstanceSet,
    test: RefTest,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(
            "SELECT sr.from_object AS object_id, sr.dfs_enter AS dfs_enter, \
                    sr.relation AS relation, sr.nesting_level AS nesting_level \
             FROM index.symbol_refs sr WHERE ",
        )
        .eph_visibility("sr.layer", vis)
        .sql(" AND ")
        .targets_symbols_of("sr", "si", seed.into(), vis, Hint::Index)
        .sql(and_passes("sr", test))
        .build()
}

/// The second step of the walk: the declarations around the `points` of
/// [`walk_points`], as `(symbol, id)`, read only when the points were read
/// whole.
pub(crate) fn walk_referring(
    points: &Relation,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(format!(
            "SELECT pd.symbol AS symbol, pd.id AS id FROM {points} pt {around} WHERE ",
            points = points.name(),
            around = enclosing_join(RefRow::projected("pt"), "index.symbol_instances", "pd")
        ))
        .eph_visibility("pd.layer", vis)
        .sql(format!(
            " AND {}",
            points.complete_sql().expect("the walk is bounded")
        ))
        .build()
}

/// A compiled core's walk from a target, first step (unit A4b,
/// `read/compiled.rs`): [`walk_points`]'s text with the symbol each
/// reference names kept, as `near_symbol`: the seed's side of the pair.  One
/// row per reference, so the walk's budget counts what it counted.
pub(crate) fn walk_points_paired(
    seed: &InstanceSet,
    test: RefTest,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(
            "SELECT sr.to_symbol AS near_symbol, sr.from_object AS object_id, \
                    sr.dfs_enter AS dfs_enter, sr.relation AS relation, \
                    sr.nesting_level AS nesting_level \
             FROM index.symbol_refs sr WHERE ",
        )
        .eph_visibility("sr.layer", vis)
        .sql(" AND ")
        .targets_symbols_of("sr", "si", seed.into(), vis, Hint::Index)
        .sql(and_passes("sr", test))
        .build()
}

/// The second step of a compiled core's walk from a target: the
/// declarations around the `points` of [`walk_points_paired`], as
/// `(near_symbol, symbol, id)`, read WHETHER OR NOT the points were read
/// whole.  A cut walk keeps what it reached (decision 12: a lower bound),
/// where the probe's [`walk_referring`] drops it; and the symbol the
/// reference names stays with the declaration it sits in, so the core keeps
/// the seed's rows from the pairs that survive instead of testing them back.
pub(crate) fn walk_referring_paired(
    points: &Relation,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(format!(
            "SELECT pt.near_symbol AS near_symbol, pd.symbol AS symbol, pd.id AS id \
             FROM {points} pt {around} WHERE ",
            points = points.name(),
            around = enclosing_join(RefRow::projected("pt"), "index.symbol_instances", "pd")
        ))
        .eph_visibility("pd.layer", vis)
        .build()
}

/// A compiled core's test of `candidates` against a statement whose rows are
/// known (`extents_name`, its extents): the candidates whose INSTANCE
/// encloses a reference to one of its symbols, as `{prefix}_refs (id)`, read
/// from THE SMALLER SIDE (unit A4b).  The probe's [`lateral_test`] makes one
/// probe per candidate and symbol; reading the references to the symbols and
/// joining them to the candidates on their object visits each such reference
/// once.  Which is fewer depends on the data: the per-row probes took 0.55 s
/// for the 931 instances of `mod("amdgpu")` against 820 kept functions,
/// where their 4,945 references take 3 ms; the references to `u32` took 49 ms
/// where 931 probes take 5 ms (kernel, A4b).  So the references are counted
/// first, bounded at the number of probes (`{prefix}_probes`), and the arm
/// that visits fewer rows runs; the other is behind a one-time filter that is
/// false.  The count is a decision, not a read of the answer: past its bound
/// it says "the probes are fewer", nothing is cut.  Both arms give the same
/// rows (the agreement test below).
///
/// OPEN (A4b): a reference read and a probe are counted as equal, though a
/// probe costs more (it descends the unique index, then reads the heap);
/// the rule is "fewer rows visited", not a measured ratio, which would be a
/// number to keep true.  And only this arm has two sides here: the test the
/// other way ("a reference inside the neighbour names the candidate's
/// symbol", [`super::references_in::lateral_test`]) is the probe's, not
/// measured slow on the kernel queries of A4b.
pub(crate) fn smaller_side_test(
    prefix: &str,
    candidates: &RelationName,
    extents_name: &RelationName,
    test: RefTest,
    vis: &EphVisibility,
) -> Vec<Relation> {
    let probes = Relation::new(
        format!("{prefix}_probes"),
        EphSqlFragment::<diesel::sql_types::BigInt>::builder()
            .sql(format!(
                "SELECT (SELECT count(*) FROM {candidates}) * \
                        (SELECT count(DISTINCT symbol) FROM {extents_name}) AS probes"
            ))
            .build(),
    );
    let visits = Relation::new(
        format!("{prefix}_visits"),
        EphSqlFragment::<diesel::sql_types::BigInt>::builder()
            .sql(format!(
                "SELECT count(*) AS refs FROM (SELECT 1 \
                   FROM (SELECT DISTINCT symbol FROM {extents_name}) n \
                   JOIN index.symbol_refs sr ON sr.to_symbol = n.symbol WHERE "
            ))
            .eph_visibility("sr.layer", vis)
            .sql(format!(
                "{} LIMIT (SELECT probes FROM {}) + 1) x",
                and_passes("sr", test),
                probes.name()
            ))
            .build(),
    );
    let fewer_references = format!(
        "(SELECT refs FROM {}) <= (SELECT probes FROM {})",
        visits.name(),
        probes.name()
    );
    let refs = smaller_side_arms(
        prefix,
        candidates,
        extents_name,
        test,
        vis,
        &fewer_references,
    );
    vec![probes, visits, refs]
}

/// The two arms of [`smaller_side_test`], as `{prefix}_refs (id)`: the
/// references read from the symbols where `fewer_references` holds, the
/// per-row probes where it does not.
fn smaller_side_arms(
    prefix: &str,
    candidates: &RelationName,
    extents_name: &RelationName,
    test: RefTest,
    vis: &EphVisibility,
    fewer_references: &str,
) -> Relation {
    Relation::new(
        format!("{prefix}_refs"),
        EphSqlFragment::<diesel::sql_types::BigInt>::builder()
            .sql(format!(
                "(SELECT c.id AS id FROM (SELECT DISTINCT symbol FROM {extents_name}) n \
                   JOIN index.symbol_refs sr ON sr.to_symbol = n.symbol \
                   JOIN {candidates} c ON {} WHERE ",
                sits_in("sr", "c")
            ))
            .eph_visibility("sr.layer", vis)
            .sql(format!(
                "{} AND {fewer_references}) UNION ALL (SELECT c.id AS id FROM {candidates} c \
                   CROSS JOIN (SELECT DISTINCT symbol FROM {extents_name}) n \
                   CROSS JOIN LATERAL (SELECT 1 FROM index.symbol_refs sr WHERE ",
                and_passes("sr", test)
            ))
            .eph_visibility("sr.layer", vis)
            .sql(format!(
                " AND sr.to_symbol = n.symbol AND {}{} LIMIT 1) hit WHERE NOT ({fewer_references}))",
                sits_in("sr", "c"),
                and_passes("sr", test)
            ))
            .build(),
    )
}

/// The probe's test against a child neighbour, as the body of a relation:
/// the rows of `candidates` (`symbol, id, object_id, dfs_enter, dfs_exit`)
/// whose INSTANCE encloses a reference to one of the symbols of
/// `extents_name` (the neighbour's extents), as `id`.
pub(crate) fn lateral_test(
    candidates: &RelationName,
    extents_name: &RelationName,
    test: RefTest,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    // The candidate INSTANCE encloses a reference to one of the
    // neighbour's symbols: asked per candidate and symbol, which is
    // one probe of the references' unique index.
    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(format!(
            "SELECT c.id AS id FROM {candidates} c \
             CROSS JOIN (SELECT DISTINCT symbol FROM {extents_name}) n \
             CROSS JOIN LATERAL (SELECT 1 FROM index.symbol_refs sr WHERE "
        ))
        .eph_visibility("sr.layer", vis)
        .sql(format!(
            " AND sr.to_symbol = n.symbol AND {}{} LIMIT 1) hit",
            sits_in("sr", "c"),
            and_passes("sr", test)
        ))
        .build()
}

/// `which_relate`'s bounded read from the children: the references `test`
/// admits to the symbols of the relation `ask_children` of the same
/// statement, as points `(object_id, dfs_enter, symbol, relation,
/// nesting_level)`.  The symbols are a relation already, so the target is a
/// semi-join on it and reads no instance table.
pub(crate) fn ask_points(
    test: RefTest,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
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
        .build()
}

/// The rows `which_relate` wants, from the points of [`ask_points`]: the
/// parents (`ask_parents`) the points sit in, or the children whose symbol a
/// point in a parent names.  `complete` is the points' completeness test as
/// a conjunct, or nothing.
pub(crate) fn ask_answer(want: AskSide, complete: &str) -> String {
    // The parents a reference belongs to.
    let referred = enclosing_join(RefRow::projected("t"), "ask_parents", "p");
    match want {
        AskSide::Parents => {
            format!("SELECT DISTINCT p.id FROM ask_points t {referred} WHERE TRUE{complete}")
        }
        AskSide::Children => format!(
            "SELECT y.id FROM ask_children y WHERE y.symbol IN \
               (SELECT t.symbol FROM ask_points t {referred}){complete}"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::super::relation::SymbolsOf;
    use super::*;
    use crate::db_diesel::selection::{EphContext, RootLayer};
    use crate::symbols::{SymbolId, SymbolInstanceId};

    /// Pins the partition at the SQL level, with no database: each arm of
    /// the ephemeral half holds its driver to the chain, the members before
    /// it to the roots and those after it to roots ∪ chain, and the
    /// persistent instantiation does not embed the chain ids anywhere (its
    /// rendered SQL + binds are the cache key -- chain-freedom IS the
    /// sharing guarantee; root ids in the binds are by design, they scope
    /// the key to the visible projects).
    #[test]
    fn each_arm_holds_its_driver_to_the_chain_and_the_persistent_half_is_chain_free() {
        let mut eph = EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 424242,
            name: "p1".to_string(),
            hash: vec![0x42; 32],
        }]);
        eph.push_materialisation(&[(424242, -7)]);
        let roots = "[424242]";
        let chain = "[-7]";
        let visible = "[424242, -7]";
        let source = "[1, 2]";
        let limit_free = |vis: &EphVisibility| {
            let sources = InstanceSet::Ids(SymbolInstanceId::all([1, 2]));
            let q = build_parents_query((&sources).into(), RefTest::EVERY, vis);
            format!("{}", diesel::debug_query::<Pg, _>(&q))
        };

        // The members, in the order they are rendered: the source instances
        // of the target semi-join (`si2`, the first filter), the reference,
        // the declaration, its symbol.  The binds come in the same order,
        // `si2`'s with the source ids.
        let first = EphVisibility::arm(&eph, 0);
        let sql = limit_free(&first);
        assert_eq!(first.members(), 4, "{sql}");
        let binds = |sql: &str| sql.split("-- binds: ").nth(1).unwrap().to_string();
        let expected = [
            // The source instances on the chain, giving no symbol a root
            // instance of the set gives; everything else anywhere visible.
            format!("[{chain}, {source}, {roots}, {source}, {visible}, {visible}, {visible}"),
            format!("[{roots}, {source}, {chain}, {visible}, {visible}"),
            format!("[{roots}, {source}, {roots}, {chain}, {visible}"),
            format!("[{roots}, {source}, {roots}, {roots}, {chain}"),
        ];
        for (driver, expected) in expected.iter().enumerate() {
            let vis = EphVisibility::arm(&eph, driver);
            let sql = limit_free(&vis);
            assert!(binds(&sql).starts_with(expected), "arm {driver}: {sql}");
            assert_eq!(vis.members(), 4, "arm {driver}: {sql}");
        }
        // What the driver's semi-join renders is `fragments.rs`'s test.

        let pvis = EphVisibility::root_only(&eph);
        let psql = limit_free(&pvis);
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

    /// The same partition with the symbols held: the source member binds the
    /// symbols of the instances in its layers, and as the driver those of
    /// the chain's instances that no root instance gives.  The persistent
    /// half binds neither a chain layer nor a symbol only the chain gives.
    #[test]
    fn held_symbols_are_bound_by_the_layer_of_their_instance() {
        let mut eph = EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 424242,
            name: "p1".to_string(),
            hash: vec![0x42; 32],
        }]);
        eph.push_materialisation(&[(424242, -7)]);
        // Symbol 5 has an instance at the root and one on the chain; 6 only
        // one on the chain (an ephemeral instance of a persistent symbol is
        // the same as a symbol of the chain here: the instance decides).
        let held = SymbolsOf::from_pairs([
            (-7, SymbolId::new(6)),
            (424242, SymbolId::new(5)),
            (-7, SymbolId::new(5)),
            (424242, SymbolId::new(5)),
        ]);
        let render = |vis: &EphVisibility| {
            let q = build_parents_query((&held).into(), RefTest::EVERY, vis);
            let sql = format!("{}", diesel::debug_query::<Pg, _>(&q));
            assert!(
                sql.contains("symbol_refs.to_symbol = ANY($1)"),
                "the symbols are bound as values: {sql}"
            );
            assert!(!sql.contains("si2"), "no instance is read: {sql}");
            sql.split("-- binds: ").nth(1).unwrap().to_string()
        };
        let (roots, chain, visible) = ("[424242]", "[-7]", "[424242, -7]");
        let expected = [
            format!("[[6], {visible}, {visible}, {visible}"),
            format!("[[5], {chain}, {visible}, {visible}"),
            format!("[[5], {roots}, {chain}, {visible}"),
            format!("[[5], {roots}, {roots}, {chain}"),
        ];
        for (driver, expected) in expected.iter().enumerate() {
            let vis = EphVisibility::arm(&eph, driver);
            let binds = render(&vis);
            assert!(binds.starts_with(expected), "arm {driver}: {binds}");
            assert_eq!(vis.members(), 4, "arm {driver}: {binds}");
        }
        let persistent = render(&EphVisibility::root_only(&eph));
        assert!(
            persistent.starts_with(&format!("[[5], {roots}, {roots}, {roots}")),
            "{persistent}"
        );
        assert!(
            !persistent.contains("-7") && !persistent.contains('6'),
            "{persistent}"
        );
        assert!(render(&EphVisibility::combined(&eph)).starts_with(&format!("[[5, 6], {visible}")));
    }
}

/// THE VARIANTS OF "REFERENCES TO" AGREE.  On the fixture of
/// [`super::agreement`], for each set of instances and each reference test,
/// every variant answers the declarations that refer to the set's symbols,
/// projected to what they have in common, and the same set: the family read
/// is the reference, and each other variant is compared with it where their
/// domains overlap.
///
/// Not compared: `refs_parents_of_expr` under a narrower test, because it
/// reads none (a pre-filter, see its doc); it is compared under every
/// reference.
#[cfg(test)]
mod agreement {
    use super::super::agreement::{database, extents, iids, set, with, Fixture};
    use super::*;
    use crate::db_diesel::selection::EphContext;
    use crate::models_diesel::SymbolInstance;
    use crate::roles::{Relation as Rel, Roles};
    use diesel::sql_types::BigInt;
    use std::collections::{BTreeMap, BTreeSet};

    fn tests() -> Vec<(&'static str, RefTest)> {
        vec![
            ("every", RefTest::EVERY),
            ("call", RefTest::stating(Roles::CALL).unwrap()),
            ("ordinary", RefTest::ORDINARY),
            ("holds", RefTest::relation(Rel::Holds)),
        ]
    }

    /// The sets of instances whose symbols are referred to: one instance,
    /// one with duplicates, one across the two layers, symbols referred to
    /// by relation rows, one referred to from outside every function, none.
    fn seeds() -> Vec<Vec<i64>> {
        vec![
            vec![40],
            vec![41, 40, 41],
            vec![-41, 30],
            vec![70, 90, 110, 120, 140],
            vec![610],
            vec![],
        ]
    }

    #[tokio::test(flavor = "current_thread")]
    async fn every_variant_of_references_to_agrees() -> anyhow::Result<()> {
        let docker = testcontainers::clients::Cli::default();
        let (_node, url) = database(&docker).await?;
        let f = Fixture::load(&url).await?;
        let mut compared = 0;
        for (context, eph) in f.contexts() {
            let instances = f.instances(eph).await;
            let symbol_of: BTreeMap<i64, i64> = instances.iter().copied().collect();
            let all: Vec<i64> = instances.iter().map(|(id, _)| *id).collect();
            for (name, test) in tests() {
                for seed in seeds() {
                    let at = format!("{context}, {name}, {seed:?}");
                    compared += agree(&f, eph, test, &seed, &all, &symbol_of, &at).await;
                }
            }
        }
        assert!(compared > 200, "the test compared too little: {compared}");
        Ok(())
    }

    async fn agree(
        f: &Fixture,
        eph: &EphContext,
        test: RefTest,
        seed: &[i64],
        all: &[i64],
        symbol_of: &BTreeMap<i64, i64>,
        at: &str,
    ) -> usize {
        let vis = EphVisibility::combined(eph);
        let seed_set = InstanceSet::Ids(iids(seed));
        let mut compared = 0;

        // The family read: (reference, declaration it sits in), with the
        // instances named.
        let family: Vec<(SymbolRef, SymbolInstance)> = f
            .rows(build_parents_query((&seed_set).into(), test, &vis))
            .await;
        // With their symbols held, as the parents family binds them: the same
        // rows.
        let held = f.held(seed).await;
        let bound: Vec<(SymbolRef, SymbolInstance)> = f
            .rows(build_parents_query((&held).into(), test, &vis))
            .await;
        let pairs = |rows: &[(SymbolRef, SymbolInstance)]| -> BTreeSet<(i64, i64)> {
            rows.iter().map(|(sr, pd)| (sr.id, pd.id)).collect()
        };
        assert_eq!(bound.len(), family.len(), "held symbols, {at}");
        assert_eq!(pairs(&bound), pairs(&family), "held symbols, {at}");
        compared += 1;
        let declarations = set(family.iter().map(|(_, pd)| pd.id));
        // What each declaration refers to among the seed's symbols.
        let referred_from: BTreeSet<(i64, i64)> = family
            .iter()
            .map(|(sr, pd)| (pd.id, sr.to_symbol))
            .collect();

        // The probe's role.
        let role: Vec<(i64, i64)> = f
            .rows(with::<(BigInt, BigInt)>(
                vec![Relation::new("role", role_body(&seed_set, test, &vis))],
                "SELECT symbol, id FROM role",
            ))
            .await;
        assert_eq!(set(role.iter().map(|r| r.1)), declarations, "role, {at}");
        assert!(
            role.iter().all(|(s, id)| symbol_of.get(id) == Some(s)),
            "role names each declaration with its symbol, {at}"
        );
        compared += 1;

        // The walk from a child: points, then the declarations around them.
        let points = Relation::new("points", walk_points(&seed_set, test, &vis)).bounded(100_000);
        let around = Relation::new("around", walk_referring(&points, &vis));
        let walked: Vec<i64> = f
            .rows(with::<BigInt>(
                vec![points, around],
                "SELECT id FROM around",
            ))
            .await;
        assert_eq!(set(walked), declarations, "walk, {at}");
        compared += 1;

        // The lateral test, against every candidate and against a few.
        for candidates in [all.to_vec(), vec![610, 600, 20, 10, 60, 620, -620, 510]] {
            let cands = extents("cands", &InstanceSet::Ids(iids(&candidates)), &vis);
            let ext = extents("ext", &seed_set, &vis);
            let hit = Relation::new("hit", lateral_test(cands.name(), ext.name(), test, &vis));
            let tested: Vec<i64> = f
                .rows(with::<BigInt>(vec![cands, ext, hit], "SELECT id FROM hit"))
                .await;
            let expected: BTreeSet<i64> = declarations
                .intersection(&set(candidates.iter().copied()))
                .copied()
                .collect();
            assert_eq!(set(tested), expected, "lateral test, {at}");
            compared += 1;
        }

        // A compiled core's walk from a target: the same declarations, each
        // with the symbol its reference names.
        let points =
            Relation::new("points", walk_points_paired(&seed_set, test, &vis)).bounded(100_000);
        let around = Relation::new("around", walk_referring_paired(&points, &vis));
        let paired: Vec<(i64, i64)> = f
            .rows(with::<(BigInt, BigInt)>(
                vec![points, around],
                "SELECT id, near_symbol FROM around",
            ))
            .await;
        assert_eq!(
            paired.iter().copied().collect::<BTreeSet<_>>(),
            referred_from,
            "paired walk, {at}"
        );
        compared += 1;

        // A compiled core's test from the smaller side: either arm, and the
        // rule, give the lateral test's rows.
        for candidates in [all.to_vec(), vec![610, 600, 20, 10, 60, 620, -620, 510]] {
            let expected: BTreeSet<i64> = declarations
                .intersection(&set(candidates.iter().copied()))
                .copied()
                .collect();
            for fewer_references in ["TRUE", "FALSE"] {
                let cands = extents("cands", &InstanceSet::Ids(iids(&candidates)), &vis);
                let ext = extents("ext", &seed_set, &vis);
                let arms = smaller_side_arms(
                    "side",
                    cands.name(),
                    ext.name(),
                    test,
                    &vis,
                    fewer_references,
                );
                let tested: Vec<i64> = f
                    .rows(with::<BigInt>(
                        vec![cands, ext, arms],
                        "SELECT id FROM side_refs",
                    ))
                    .await;
                assert_eq!(
                    set(tested),
                    expected,
                    "smaller side {fewer_references}, {at}"
                );
                compared += 1;
            }
            let cands = extents("cands", &InstanceSet::Ids(iids(&candidates)), &vis);
            let ext = extents("ext", &seed_set, &vis);
            let mut relations = vec![];
            let steps = smaller_side_test("side", cands.name(), ext.name(), test, &vis);
            relations.push(cands);
            relations.push(ext);
            relations.extend(steps);
            let tested: Vec<i64> = f
                .rows(with::<BigInt>(relations, "SELECT id FROM side_refs"))
                .await;
            assert_eq!(set(tested), expected, "smaller side, {at}");
            compared += 1;
        }

        // The ask, read from the children, for every parent and for a few.
        for parents in [all.to_vec(), vec![610, 20, 600, 600]] {
            let parent_set = set(parents.iter().copied());
            for want in [AskSide::Parents, AskSide::Children] {
                let relations = vec![
                    extents("ask_parents", &InstanceSet::Ids(iids(&parents)), &vis),
                    extents("ask_children", &seed_set, &vis),
                    Relation::new("ask_points", ask_points(test, &vis)),
                ];
                let asked: Vec<i64> = f
                    .rows(with::<BigInt>(relations, &ask_answer(want, "")))
                    .await;
                let expected: BTreeSet<i64> = match want {
                    AskSide::Parents => declarations.intersection(&parent_set).copied().collect(),
                    AskSide::Children => seed
                        .iter()
                        .copied()
                        .filter(|y| {
                            referred_from.iter().any(|(pd, s)| {
                                parent_set.contains(pd) && symbol_of.get(y) == Some(s)
                            })
                        })
                        .collect(),
                };
                assert_eq!(set(asked), expected, "ask {want:?}, {at}");
                compared += 1;
            }
        }

        // The scope pre-filter reads no test: compared under every reference.
        if test.is_every() {
            use crate::schema_diesel::symbol_instances;
            let scoped: Vec<i64> = f
                .rows(
                    symbol_instances::table
                        .filter(vis.pred("symbol_instances.layer"))
                        .filter(refs_parents_of_expr(&seed_set, &vis))
                        .select(symbol_instances::id),
                )
                .await;
            assert_eq!(set(scoped), declarations, "scope pre-filter, {at}");
            compared += 1;
        }
        compared
    }
}
