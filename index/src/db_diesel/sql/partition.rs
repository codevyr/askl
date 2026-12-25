//! THE HALVES OF A PARTITIONED READ ARE EXACT.
//!
//! For every read `Index::cached_load_partitioned` loads, on the fixture of
//! [`super::agreement`] with chain rows in every layered table, the
//! persistent half (every member at the roots) and the ephemeral half (one
//! arm per member, `UnionAll`) are disjoint, and together they are the rows
//! of the read with roots and chain at once (Combined), each once.  The
//! cases are the ones where a row is the ephemeral half's by one table
//! alone: only the reference, only the declaration, only the symbol, only
//! the instance a semi-join reads (or whose symbol the parents read binds,
//! held with its layer), or only the object (no object is in an
//! ephemeral layer, so such a row is no half's and not the Combined read's
//! either: the condition on an object names the roots).
//!
//! Each family read is also checked under every traversal a read can carry
//! there: the listing in each mode and its complement (`Traversal`'s table),
//! so a test on a folded symbol is seen deciding a row of either half.
//!
//! The rows added here (to this test's database only) are written to put a
//! single member on the chain, which the engine would not always write (a
//! persistent reference inside an ephemeral declaration, a persistent
//! instance of an ephemeral symbol): the partition is an algebra over the
//! rows, whatever wrote them.
//!
//! ```text
//!   /b.c (file 600), as in `agreement.rs`, and in it
//!     caller (610)
//!       -1007            an ephemeral reference to `kept`   (only the reference)
//!       -1013            an ephemeral reference to `plain`  (only the reference: with
//!                        -1008 the chain holds two references to `plain`, more than
//!                        the one object of `[610, 41]`, so the edge read's arm
//!                        driven by the reference probes `plain` per object)
//!       1010             a reference to `ephemeral` (-63)   (only the symbol)
//!       ephemeral (630)  an instance of the ephemeral symbol -63, folded
//!         1011           a reference to `plain`             (only the declaration's symbol)
//!         plain (660)    an instance of `plain`             (only its container's symbol)
//!     helper (-620, eph)
//!       1009             a reference to `plain`             (only the declaration)
//!     hidden (670)       a persistent instance of a folded symbol, and in it
//!       plain (680)      an instance of `plain`             (a persistent folded container)
//!     plain (-41, eph)   an ephemeral instance of `plain`   (only the semi-join's instance)
//!   /c.c (object -3, in the ephemeral layer)                (only the object)
//!     outside (640)      a persistent instance, and in it
//!       1012             a reference to `plain`
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;

use diesel::pg::Pg;
use diesel::prelude::*;
use diesel::query_builder::{Query, QueryFragment};
use diesel_async::AsyncPgConnection;

use super::super::read::ContainmentEdge;
use super::super::read::{ImplicitEdge, Index};
use super::super::relation::{InstanceSet, Targets, UnionAll, With};
use super::super::sql_cache::RowKey;
use super::agreement::{database, iids, Fixture, EPH_LAYER, ROOT_LAYER};
use super::containment::{
    build_has_children_query, containers_of, has_children_candidates, has_edges_relations,
    HasEdgesBetween, HeldSide,
};
use super::mixins::{EphVisibility, PARENT_DECLS_ALIAS};
use super::references_in::{
    build_children_query, children_in_scope, edges_relations, EdgeSide, EdgesBetween,
};
use super::references_to::build_parents_query;
use crate::db_diesel::selection::EphContext;
use crate::db_diesel::{ReadLimit, Traversal, TraversalMode};
use crate::edge::RefTest;
use crate::models_diesel::{Object, Project, Symbol, SymbolInstance, SymbolRef};
use crate::roles::Roles;

type Current = (Symbol, SymbolInstance, Object, Project);
type Parent = (SymbolRef, SymbolInstance);
type Child = (Symbol, Symbol, SymbolInstance, SymbolRef, Object);
type HasParent = (Symbol, SymbolInstance, Symbol, SymbolInstance);
type HasChild = (Symbol, SymbolInstance, Symbol, SymbolInstance, Object);

/// The rows that put one member at a time on the chain (see the module doc).
pub(super) fn single_member_rows() -> String {
    let call = Roles::CALL.bits();
    format!(
        "SET search_path TO index, public;
         INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash, layer)
         VALUES (-3, 1, 'c.c', '/c.c', 'cc', 'hc', {EPH_LAYER});
         INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope, layer, folded)
         VALUES (-63, 'ephemeral', 1, 1, 1, {EPH_LAYER}, TRUE),
                (64, 'outside', 1, 1, 1, {ROOT_LAYER}, FALSE);
         INSERT INTO symbol_instances
             (id, symbol, object_id, offset_range, content_range, instance_type, layer, nesting_level, dfs_enter, dfs_exit)
         VALUES (630, -63, 2, int4range(130, 140), int4range(130, 140), 1, {ROOT_LAYER}, 2, 2060, 2070),
                (660, 4, 2, int4range(134, 136), int4range(134, 136), 1, {ROOT_LAYER}, 3, 2062, 2063),
                (670, 11, 2, int4range(460, 490), int4range(460, 490), 1, {ROOT_LAYER}, 2, 7000, 7100),
                (680, 4, 2, int4range(470, 475), int4range(470, 475), 1, {ROOT_LAYER}, 3, 7010, 7011),
                (640, 64, -3, int4range(0, 100), int4range(0, 100), 1, {ROOT_LAYER}, 0, 1024, 2048);
         INSERT INTO symbol_refs
             (id, to_symbol, from_object, from_offset_range, layer, nesting_level, dfs_enter, roles, relation)
         OVERRIDING SYSTEM VALUE
         VALUES (1009, 4, 2, int4range(405, 406), {ROOT_LAYER}, 3, 5122, {call}, 0),
                (1010, -63, 2, int4range(120, 121), {ROOT_LAYER}, 2, 2053, {call}, 0),
                (1011, 4, 2, int4range(132, 133), {ROOT_LAYER}, 3, 2061, {call}, 0),
                (1012, 4, -3, int4range(10, 11), {ROOT_LAYER}, 1, 1025, {call}, 0),
                (-1013, 4, 2, int4range(196, 198), {EPH_LAYER}, 2, 2054, {call}, 0);"
    )
}

/// The halves of one read, by row key.
struct Halves<K> {
    persistent: BTreeSet<K>,
    ephemeral: BTreeSet<K>,
}

impl<K> Halves<K> {
    /// How many rows the halves hold, for the test to say it read some.
    fn rows(&self) -> usize {
        self.persistent.len() + self.ephemeral.len()
    }
}

/// Read `build` three ways and check the halves are a partition of the
/// Combined read: no row in both, no row twice in one, none missing, none
/// extra.
async fn halves<Q, T, F>(f: &Fixture, eph: &EphContext, at: &str, build: F) -> Halves<T::Key>
where
    F: Fn(&EphVisibility) -> Q,
    Q: diesel_async::methods::LoadQuery<'static, AsyncPgConnection, T>
        + QueryFragment<Pg>
        + Query
        + 'static,
    UnionAll<Q>: diesel_async::methods::LoadQuery<'static, AsyncPgConnection, T> + 'static,
    T: RowKey + Send + 'static,
    T::Key: Ord + Debug + Clone,
{
    let keys = |rows: Vec<T>| -> Vec<T::Key> { rows.iter().map(RowKey::row_key).collect() };
    let combined = keys(f.rows(build(&EphVisibility::combined(eph))).await);
    let persistent = keys(f.rows(build(&EphVisibility::root_only(eph))).await);
    let ephemeral = keys(
        f.rows(Index::ephemeral_half(eph, None, &build).expect("a partitioned read"))
            .await,
    );
    let set = |keys: &[T::Key]| keys.iter().cloned().collect::<BTreeSet<_>>();
    let (c, p, e) = (set(&combined), set(&persistent), set(&ephemeral));
    assert_eq!(
        c.len(),
        combined.len(),
        "the Combined read holds each row once, {at}"
    );
    assert_eq!(
        p.len(),
        persistent.len(),
        "the persistent half holds each row once, {at}"
    );
    assert_eq!(
        e.len(),
        ephemeral.len(),
        "the ephemeral half holds each row once, {at}"
    );
    assert!(
        p.is_disjoint(&e),
        "no row in both halves, {at}: {:?}",
        p.intersection(&e)
    );
    let union: BTreeSet<T::Key> = p.union(&e).cloned().collect();
    assert_eq!(union, c, "the halves are the Combined read, {at}");
    Halves {
        persistent: p,
        ephemeral: e,
    }
}

/// Every instance of the fixture, persistent and ephemeral, as sources.
fn everything() -> Vec<i64> {
    vec![
        10, 20, 30, 40, 60, 70, 80, 90, 100, 110, 120, 130, 140, 500, 510, 600, 610, 620, -620, 41,
        31, -41, 630, 660, 670, 680, 640,
    ]
}

fn seeds() -> Vec<Vec<i64>> {
    vec![
        everything(),
        vec![40],
        vec![-41],
        vec![41, -41],
        vec![610],
        vec![600],
        vec![-620, 630],
        vec![660],
        vec![640],
        vec![610, 41],
        vec![],
    ]
}

#[tokio::test(flavor = "current_thread")]
async fn the_halves_of_every_partitioned_read_are_the_combined_read() -> anyhow::Result<()> {
    let docker = testcontainers::clients::Cli::default();
    let (_node, url) = database(&docker).await?;
    let f = Fixture::load(&url).await?;
    {
        use diesel::connection::SimpleConnection;
        diesel::pg::PgConnection::establish(&url)?.batch_execute(&single_member_rows())?;
    }
    let limit = 10_000i64;
    // The traversals a family read carries, by the side it walks to: the
    // listing in each mode (`Unnest` renders as `Unfolded`) and the
    // complement.
    let downward = [
        (
            "listed",
            Traversal::default().direct_only(TraversalMode::Unfolded),
        ),
        (
            "listed nested",
            Traversal::default().direct_only(TraversalMode::Nested),
        ),
        ("complement", Traversal::default().folded_only()),
    ];
    let upward = [
        (
            "listed",
            Traversal::default().innermost_only(TraversalMode::Unfolded),
        ),
        (
            "listed nested",
            Traversal::default().innermost_only(TraversalMode::Nested),
        ),
        ("complement", Traversal::default().folded_only()),
    ];
    let mut seen = Seen::default();

    for (context, eph) in f.contexts() {
        for seed in seeds() {
            let at = |read: &str| format!("{read}, {context}, {seed:?}");
            let ids = iids(&seed);

            // The statement's own read, by its instances.
            let h = halves::<_, Current, _>(&f, eph, &at("current"), |vis| {
                use crate::schema_diesel::symbol_instances;
                super::super::read::build_current_query(vis)
                    .filter(symbol_instances::id.eq_any(ids.clone()))
                    .limit(limit)
            })
            .await;
            seen.rows += h.rows();
            seen.current.extend(h.ephemeral);

            let named = InstanceSet::Ids(ids.clone());
            let held = f.held(&seed).await;
            for test in [RefTest::EVERY, RefTest::stating(Roles::CALL).unwrap()] {
                // The references to the seed's symbols, and the declarations
                // they sit in; unscoped and scoped to a few declarations; the
                // seed's instances named, and their symbols held (the member
                // is then a bound value filtered by the instance's layer).
                for (form, targets) in [
                    ("named", Targets::Instances(&named)),
                    ("held", Targets::Symbols(&held)),
                ] {
                    let h =
                        halves::<_, Parent, _>(&f, eph, &at(&format!("parents, {form}")), |vis| {
                            build_parents_query(targets, test, vis).limit(limit)
                        })
                        .await;
                    seen.rows += h.rows();
                    if form == "held" {
                        seen.parents_held.extend(h.ephemeral.iter().cloned());
                    }
                    seen.parents.extend(h.ephemeral);
                    for (name, traversal) in &upward {
                        let h = halves::<_, Parent, _>(
                            &f,
                            eph,
                            &at(&format!("parents, {form}, {name}")),
                            |vis| {
                                let mut q = build_parents_query(targets, test, vis);
                                if let Some(expr) = traversal.compose_parents(vis) {
                                    q = q.filter(expr);
                                }
                                q.limit(limit)
                            },
                        )
                        .await;
                        seen.traversed(format!("parents, {name}"), h);
                    }
                    let h = halves::<_, Parent, _>(
                        &f,
                        eph,
                        &at(&format!("parents, {form}, scoped")),
                        |vis| {
                            use crate::schema_diesel::symbol_instances;
                            build_parents_query(targets, test, vis)
                                .filter(
                                    PARENT_DECLS_ALIAS
                                        .field(symbol_instances::dsl::id)
                                        .eq_any(iids(&[610, -620, 630, 640])),
                                )
                                .limit(limit)
                        },
                    )
                    .await;
                    assert!(h
                        .ephemeral
                        .iter()
                        .all(|(_, d)| [610, -620, 630, 640].contains(d)));
                }

                // What the seed refers to; unscoped, under the listing, and
                // in a scope that holds an ephemeral instance.
                let sources = InstanceSet::Ids(ids.clone());
                let h = halves::<_, Child, _>(&f, eph, &at("children"), |vis| {
                    build_children_query(&sources, test, vis).limit(limit)
                })
                .await;
                seen.rows += h.rows();
                seen.children.extend(h.ephemeral);
                for (name, traversal) in &downward {
                    let h =
                        halves::<_, Child, _>(&f, eph, &at(&format!("children, {name}")), |vis| {
                            let mut q = build_children_query(&sources, test, vis);
                            if let Some(expr) = traversal.compose_children(vis) {
                                q = q.filter(expr);
                            }
                            q.limit(limit)
                        })
                        .await;
                    seen.traversed(format!("children, {name}"), h);
                }
                let scope = InstanceSet::Ids(iids(&[-41, 30, 630]));
                let h = halves::<_, Child, _>(&f, eph, &at("children, scoped"), |vis| {
                    build_children_query(&sources, test, vis)
                        .filter(children_in_scope(&scope, vis))
                        .limit(limit)
                })
                .await;
                seen.rows += h.rows();
                seen.children_scoped.extend(h.ephemeral);
            }

            // Containment, both ways, by ids and through the candidates.
            let h = halves::<_, HasParent, _>(&f, eph, &at("has-parents"), |vis| {
                containers_of(ids.clone(), ReadLimit::rows(limit), vis)
            })
            .await;
            seen.rows += h.rows();
            seen.has_parents.extend(h.ephemeral);
            for (name, traversal) in &upward {
                let h = halves::<_, HasParent, _>(
                    &f,
                    eph,
                    &at(&format!("has-parents, {name}")),
                    |vis| {
                        let mut q = containers_of(ids.clone(), ReadLimit::rows(limit), vis);
                        if let Some(expr) = traversal.compose_has_parents(vis) {
                            q = q.filter(expr);
                        }
                        q
                    },
                )
                .await;
                seen.traversed(format!("has-parents, {name}"), h);
            }
            let h = halves::<_, HasChild, _>(&f, eph, &at("has-children"), |vis| {
                build_has_children_query(&InstanceSet::Ids(ids.clone()), vis).limit(limit)
            })
            .await;
            seen.rows += h.rows();
            seen.has_children.extend(h.ephemeral);
            for (name, traversal) in &downward {
                let h = halves::<_, HasChild, _>(
                    &f,
                    eph,
                    &at(&format!("has-children, {name}")),
                    |vis| {
                        let mut q = build_has_children_query(&InstanceSet::Ids(ids.clone()), vis);
                        if let Some(expr) = traversal.compose_has_children(vis) {
                            q = q.filter(expr);
                        }
                        q.limit(limit)
                    },
                )
                .await;
                seen.traversed(format!("has-children, {name}"), h);
            }
            seen.rows +=
                halves::<_, HasChild, _>(&f, eph, &at("has-children, candidates"), |vis| {
                    let candidates = has_children_candidates(ids.clone(), vis);
                    let children =
                        build_has_children_query(&InstanceSet::Of(candidates.name().clone()), vis);
                    With::new(vec![candidates], children.limit(limit))
                })
                .await
                .rows();
            // The containment edges of the seed (`find_has_edges_between`),
            // on the side the counts decide and on each side forced.
            for (name, side) in held_sides() {
                seen.rows += halves::<_, ContainmentEdge, _>(
                    &f,
                    eph,
                    &at(&format!("has-edges, side {name}")),
                    |vis| With::new(has_edges_relations(ids.clone(), vis, side), HasEdgesBetween),
                )
                .await
                .rows();
            }

            edges_agree(&f, eph, &seed, &at("edges")).await;
        }
    }

    assert!(seen.rows > 500, "the test read too little: {}", seen.rows);
    // Each case is seen: a row the ephemeral half holds by one table alone.
    let has = |rows: &BTreeSet<(i64, i64)>, row: (i64, i64), what: &str| {
        assert!(rows.contains(&row), "{what}: {row:?} not in {rows:?}");
    };
    has(&seen.parents, (1009, -620), "only the declaration");
    has(&seen.parents, (1011, 630), "only the declaration's symbol");
    has(
        &seen.parents,
        (1001, 610),
        "only the semi-join's instance (`-41`)",
    );
    has(
        &seen.parents_held,
        (1001, 610),
        "only the held symbol's instance (`-41`)",
    );
    has(
        &seen.parents_held,
        (1009, -620),
        "only the declaration, the symbols held",
    );
    has(
        &seen.parents,
        (-1008, -620),
        "the reference and its declaration",
    );
    has(&seen.children, (-1007, 610), "only the reference");
    has(&seen.children, (1010, 610), "only the symbol referred to");
    has(
        &seen.children_scoped,
        (1001, 610),
        "only the scope's instance (`-41`)",
    );
    has(
        &seen.has_children,
        (600, -41),
        "only the contained instance",
    );
    has(&seen.has_children, (610, 630), "only the contained symbol");
    has(
        &seen.has_parents,
        (-41, 600),
        "only the instance whose containers are read",
    );
    has(
        &seen.has_parents,
        (630, 610),
        "only the symbol of the instance whose containers are read",
    );
    assert!(
        seen.current.contains(&-41),
        "the own read of an ephemeral instance"
    );
    // Every traversal of every channel reads rows of both halves.
    for channel in ["children", "has-children", "parents", "has-parents"] {
        for name in ["listed", "listed nested", "complement"] {
            let read = format!("{channel}, {name}");
            let (persistent, ephemeral) = seen
                .traversals
                .get(&read)
                .map(|(p, e)| (*p, e.len()))
                .unwrap_or_default();
            assert!(
                persistent > 0 && ephemeral > 0,
                "{read}: {persistent} persistent rows, {ephemeral} ephemeral"
            );
        }
    }
    // A folded symbol on the chain decides a row of the ephemeral half by
    // itself: the complement keeps it, the listing passes over it.
    for (read, row, what) in [
        ("children", (1010, 610), "a reference to the folded symbol"),
        (
            "has-children",
            (610, 630),
            "an instance of the folded symbol",
        ),
        (
            "parents",
            (1011, 630),
            "a reference in the folded declaration",
        ),
        (
            "has-parents",
            (660, 630),
            "an instance in the folded declaration",
        ),
    ] {
        let rows = |name: &str| &seen.traversals[&format!("{read}, {name}")].1;
        assert!(
            rows("complement").contains(&row),
            "{read}, complement: {what} {row:?}"
        );
        assert!(
            !rows("listed").contains(&row),
            "{read}, listed: {what} {row:?}"
        );
    }
    // Only the object: no half holds what is in the ephemeral object, and
    // the Combined read does not either (checked by `halves`).
    assert!(
        !seen.children.iter().any(|(_, d)| *d == 640),
        "{:?}",
        seen.children
    );
    Ok(())
}

#[derive(Default)]
struct Seen {
    rows: usize,
    /// Per family read under a traversal: how many rows its persistent half
    /// held, and its ephemeral half's rows.
    traversals: BTreeMap<String, (usize, BTreeSet<(i64, i64)>)>,
    current: BTreeSet<i64>,
    parents: BTreeSet<(i64, i64)>,
    /// The parents read with the seed's symbols held.
    parents_held: BTreeSet<(i64, i64)>,
    children: BTreeSet<(i64, i64)>,
    children_scoped: BTreeSet<(i64, i64)>,
    has_parents: BTreeSet<(i64, i64)>,
    has_children: BTreeSet<(i64, i64)>,
}

impl Seen {
    /// Keep what a family read under a traversal held.
    fn traversed(&mut self, read: String, h: Halves<(i64, i64)>) {
        self.rows += h.rows();
        let entry = self.traversals.entry(read).or_default();
        entry.0 += h.persistent.len();
        entry.1.extend(h.ephemeral);
    }
}

/// The reference edges among the seed (`find_edges_between`).  The read is
/// `DISTINCT ON (from, reference)`, the target the smallest instance id, and
/// each half takes its own smallest: the halves are disjoint by their rows,
/// and collapsed by `(from, reference)` to the smallest target, as
/// `find_edges_between` collapses them, they are the Combined read.  So for
/// the side the counts decide and for each side forced (unit UE2): each
/// half counts and chooses on its own rows, and each side is complete.
async fn edges_agree(f: &Fixture, eph: &EphContext, seed: &[i64], at: &str) {
    for (name, side) in [
        ("decided", EdgeSide::DECIDED),
        ("extents", EdgeSide::EXTENTS),
        ("light", EdgeSide::LIGHT),
        ("heavy", EdgeSide::HEAVY),
    ] {
        let at = format!("{at}, side {name}");
        let build = |vis: &EphVisibility| {
            With::new(
                edges_relations(iids(seed), vis, side),
                EdgesBetween::new(None),
            )
        };
        let key = |e: &ImplicitEdge| (e.from_instance_id, e.ref_id, e.to_instance_id);
        let combined: BTreeSet<_> = f
            .rows::<_, ImplicitEdge>(build(&EphVisibility::combined(eph)))
            .await
            .iter()
            .map(key)
            .collect();
        let persistent: BTreeSet<_> = f
            .rows::<_, ImplicitEdge>(build(&EphVisibility::root_only(eph)))
            .await
            .iter()
            .map(key)
            .collect();
        let ephemeral: BTreeSet<_> = f
            .rows::<_, ImplicitEdge>(
                Index::ephemeral_half(eph, None, &build).expect("three members"),
            )
            .await
            .iter()
            .map(key)
            .collect();
        assert!(
            persistent.is_disjoint(&ephemeral),
            "edges, no row in both halves, {at}"
        );
        let mut collapsed: Vec<(i64, i64, i64)> = persistent.union(&ephemeral).copied().collect();
        collapsed.sort_unstable();
        collapsed.dedup_by_key(|(from, reference, _)| (*from, *reference));
        assert_eq!(
            collapsed.into_iter().collect::<BTreeSet<_>>(),
            combined,
            "edges, the halves collapsed are the Combined read, {at}"
        );
    }
}

/// The sides of the has-edge read: decided, and each forced.
fn held_sides() -> [(&'static str, HeldSide); 3] {
    [
        ("decided", HeldSide::DECIDED),
        ("extents", HeldSide::EXTENTS),
        ("symbols", HeldSide::SYMBOLS),
    ]
}

/// THE HALVES OF THE HAS-EDGE READ ARE ITS COMBINED READ (unit U5).  The
/// read pairs a shown row with every visible instance of a shown symbol that
/// it holds, kept or not, so an edge can be the ephemeral half's by its held
/// instance alone or by its container alone:
///
/// - an ephemeral instance of a shown symbol inside a persistent container:
///   `/b.c` (600) holds `plain`'s ephemeral instance -41, with 41 the shown
///   row of `plain`;
/// - a persistent instance of a shown symbol inside an ephemeral container:
///   the chain's place -590 of the directory `/` holds `plain`'s persistent
///   instances 660 and 680, with 41 shown.
///
/// On every side, the halves are disjoint and together the Combined read.
#[tokio::test(flavor = "current_thread")]
async fn the_halves_of_the_has_edge_read_are_its_combined_read() -> anyhow::Result<()> {
    let docker = testcontainers::clients::Cli::default();
    let (_node, url) = database(&docker).await?;
    let f = Fixture::load(&url).await?;
    {
        use diesel::connection::SimpleConnection;
        let mut connection = diesel::pg::PgConnection::establish(&url)?;
        connection.batch_execute(&single_member_rows())?;
        connection.batch_execute(&a_chain_place_of_a_container())?;
    }
    let eph = &f.chained;
    let mut seeds = seeds();
    seeds.push(vec![600, 41]);
    seeds.push(vec![-590, 41]);
    seeds.push(vec![-590, 500, 610, 620]);
    seeds.push(everything().into_iter().chain([-590]).collect());
    let mut ephemeral: BTreeSet<(i64, i64)> = BTreeSet::new();
    let mut persistent: BTreeSet<(i64, i64)> = BTreeSet::new();
    for seed in &seeds {
        for (name, side) in held_sides() {
            let h = halves::<_, ContainmentEdge, _>(
                &f,
                eph,
                &format!("has-edges of {seed:?}, side {name}"),
                |vis| With::new(has_edges_relations(iids(seed), vis, side), HasEdgesBetween),
            )
            .await;
            persistent.extend(h.persistent);
            ephemeral.extend(h.ephemeral);
        }
    }
    let has = |rows: &BTreeSet<(i64, i64)>, row: (i64, i64), what: &str| {
        assert!(rows.contains(&row), "{what}: {row:?} not in {rows:?}");
    };
    has(
        &ephemeral,
        (600, -41),
        "an ephemeral held instance, persistent container",
    );
    has(
        &ephemeral,
        (-590, 660),
        "a persistent held instance, ephemeral container",
    );
    has(
        &ephemeral,
        (-590, 41),
        "a shown row held by an ephemeral container",
    );
    has(&persistent, (600, 41), "both at the roots");
    has(
        &persistent,
        (600, 660),
        "a held instance that is not shown, at the roots",
    );
    Ok(())
}

/// UE2: the chain adds a heavy reference.  Among `caller` and an instance
/// of `plain` (one object), the arm of the ephemeral half driven by the
/// reference counts the chain's two references to `plain` (-1008, -1013)
/// against one object, reads the symbols, and probes `plain` per object;
/// and the edge it draws for -1013 is the Combined read's.
#[tokio::test(flavor = "current_thread")]
async fn a_heavy_reference_on_the_chain_is_probed_per_object() -> anyhow::Result<()> {
    use super::agreement::with;
    use diesel::sql_types::{BigInt, Bool};
    let docker = testcontainers::clients::Cli::default();
    let (_node, url) = database(&docker).await?;
    let f = Fixture::load(&url).await?;
    {
        use diesel::connection::SimpleConnection;
        diesel::pg::PgConnection::establish(&url)?.batch_execute(&single_member_rows())?;
    }
    let seed = [610, 41];
    let arm = EphVisibility::arm(&f.chained, 0);
    let chose: Vec<(i64, i64, bool)> = f
        .rows(with::<(BigInt, BigInt, Bool)>(
            edges_relations(iids(&seed), &arm, EdgeSide::DECIDED),
            "SELECT t.k, (SELECT n FROM nobj), (SELECT extent FROM side) \
             FROM tcount t WHERE t.symbol = 4",
        ))
        .await;
    assert_eq!(chose, vec![(2, 1, false)], "plain is heavy on the chain");
    let rows: Vec<ImplicitEdge> = f
        .rows(Index::ephemeral_half(
            &f.chained,
            None,
            &|vis: &EphVisibility| {
                With::new(
                    edges_relations(iids(&seed), vis, EdgeSide::DECIDED),
                    EdgesBetween::new(None),
                )
            },
        )?)
        .await;
    assert!(
        rows.iter()
            .any(|e| (e.from_instance_id, e.ref_id, e.to_instance_id) == (610, -1013, 41)),
        "the heavy chain reference is drawn: {rows:?}"
    );
    edges_agree(&f, &f.chained, &seed, "a heavy reference on the chain").await;
    Ok(())
}

/// A container in two places, one of them on the chain (unit W2): the
/// directory `/` (symbol 50) holds `/ops.h` at the roots (500) and, in the
/// ephemeral layer, `/b.c` too (-590).
fn a_chain_place_of_a_container() -> String {
    format!(
        "SET search_path TO index, public;
         INSERT INTO symbol_instances
             (id, symbol, object_id, offset_range, content_range, instance_type, layer, nesting_level, dfs_enter, dfs_exit)
         VALUES (-590, 50, 2, int4range(0, 2000), int4range(0, 2000), 5, {EPH_LAYER}, 0, 1000, 30000);"
    )
}

/// THE HALVES OF A DERIVE ARE ITS COMBINED READ (unit W2).  The derive of
/// an optional statement pairs a parent thing with a child symbol: the
/// children are read from every place of the given things (`drivers`),
/// as their held instances or every row of each held symbol
/// (`has_children_derive`), the parents from every instance of the
/// children's symbols (`has_parents_derive`).  A derive is a projection
/// (the rows of a symbol, the places of a thing), so its halves may share a
/// row (a row reached through a root row and through a chain row); merged,
/// as `cached_load_partitioned` merges them, they are the Combined read,
/// under every traversal.  And the cases the plan named, each the
/// ephemeral half's alone: a layer that adds an instance of a held symbol
/// (`plain`, -41, held by `caller` through 660); a layer that adds a place
/// of a container driver (-590 of `/`, given 500: what /b.c holds); a
/// driver on the chain whose container has a place at the roots (given
/// -590: what 500 holds, /ops.h's rows).
///
/// Each read with its drivers or children unmarked and marked (unit M2:
/// a row of a statement that says `symbol` stands for every instance of
/// its symbol), and a marked driver whose symbol has a chain instance not
/// given is the ephemeral half's mark alone.
///
/// The same of a notice's derive, driven from the rows as given (unit F2,
/// [`Drivers::Given`]): its halves are its Combined read, and so is its
/// mark, which says a given container place has a place not given.  The
/// rows are the W2 read's where it has no mark, and some of them where it
/// has; and the mark of a place on the chain (given 500, -590 not given) or
/// at the roots (given -590, 500 not given) is the ephemeral half's alone.
#[tokio::test(flavor = "current_thread")]
async fn the_halves_of_a_derive_are_its_combined_read() -> anyhow::Result<()> {
    use super::super::read::{
        derived_ids, has_children_derive, has_parents_derive, ChildKeeps, Drivers,
    };
    use crate::db_diesel::{CapOutcome, NodePredicate, SymbolCap};
    type Row = (i64, i64, i64, i64, i64, i64);
    let docker = testcontainers::clients::Cli::default();
    let (_node, url) = database(&docker).await?;
    let f = Fixture::load(&url).await?;
    {
        use diesel::connection::SimpleConnection;
        let mut connection = diesel::pg::PgConnection::establish(&url)?;
        connection.batch_execute(&single_member_rows())?;
        connection.batch_execute(&a_chain_place_of_a_container())?;
    }
    let any = NodePredicate::and(vec![]);
    let cap = SymbolCap::of_limit(ReadLimit::UNLIMITED);
    let traversals = [
        ("everything", Traversal::default()),
        (
            "listed",
            Traversal::default()
                .direct_only(TraversalMode::Unfolded)
                .innermost_only(TraversalMode::Unfolded),
        ),
        (
            "listed nested",
            Traversal::default()
                .direct_only(TraversalMode::Nested)
                .innermost_only(TraversalMode::Nested),
        ),
        ("complement", Traversal::default().folded_only()),
    ];
    // The rows, and whether the read has the mark row.
    let keys = |rows: Vec<Row>| -> (BTreeSet<(i64, i64)>, bool) {
        let marked = rows.iter().any(|r| (r.0, r.1) == (0, 0));
        let keys = rows
            .into_iter()
            .map(|r| (r.0, r.1))
            .filter(|k| *k != (0, 0))
            .collect();
        (keys, marked)
    };
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Read {
        Held,
        Symbols,
        Parents,
    }
    let mut seeds = seeds();
    seeds.extend([
        vec![500],
        vec![-590],
        vec![500, -590],
        vec![500, 610],
        vec![620],
        vec![620, -620],
    ]);
    let mut named: BTreeMap<&str, (bool, bool)> = BTreeMap::new();
    let mut read = 0;
    let mut marks = 0;
    for (context, eph) in f.contexts() {
        for seed in &seeds {
            let ids = iids(seed);
            for (name, traversal) in &traversals {
                for (which, by_symbol) in [Read::Held, Read::Symbols, Read::Parents]
                    .into_iter()
                    .flat_map(|which| [(which, false), (which, true)])
                {
                    let mut things = None;
                    for taken in [Drivers::Things { by_symbol }, Drivers::Given { by_symbol }] {
                        if which == Read::Parents && matches!(taken, Drivers::Given { .. }) {
                            continue;
                        }
                        let at = format!("{which:?}, {taken:?}, {name}, {context}, {seed:?}");
                        let build = |vis: &EphVisibility| match which {
                            Read::Held => has_children_derive(
                                &ids,
                                traversal,
                                &any,
                                None,
                                ChildKeeps::Witnesses,
                                taken,
                                cap,
                                vis,
                            ),
                            Read::Symbols => has_children_derive(
                                &ids,
                                traversal,
                                &any,
                                None,
                                ChildKeeps::Symbols,
                                taken,
                                cap,
                                vis,
                            ),
                            Read::Parents => has_parents_derive(
                                &ids,
                                by_symbol,
                                false,
                                traversal,
                                &any,
                                None,
                                crate::db_diesel::Bodies::With,
                                cap,
                                None,
                                vis,
                            ),
                        };
                        let (combined, combined_mark) =
                            keys(f.rows(build(&EphVisibility::combined(eph))).await);
                        let (persistent, persistent_mark) =
                            keys(f.rows(build(&EphVisibility::root_only(eph))).await);
                        let (ephemeral, ephemeral_mark) = keys(
                            f.rows(Index::ephemeral_half(eph, None, &build).expect("members"))
                                .await,
                        );
                        let merged: BTreeSet<(i64, i64)> =
                            persistent.union(&ephemeral).copied().collect();
                        assert_eq!(merged, combined, "the halves merged, {at}");
                        assert_eq!(
                            persistent_mark || ephemeral_mark,
                            combined_mark,
                            "the halves' marks, {at}"
                        );
                        read += combined.len();
                        match taken {
                            Drivers::Things { .. } => {
                                assert!(!combined_mark, "nothing bounds the read, {at}");
                                things = Some(combined.clone());
                            }
                            Drivers::Given { .. } => {
                                let things = things.as_ref().expect("read first");
                                assert!(combined.is_subset(things), "some of W2's rows, {at}");
                                if !combined_mark {
                                    assert_eq!(&combined, things, "unmarked, W2's rows, {at}");
                                } else {
                                    marks += 1;
                                }
                            }
                        }
                        if context != "chained" || *name != "everything" {
                            continue;
                        }
                        let mut note = |case: &'static str, row: (i64, i64)| {
                            named.insert(
                                case,
                                (ephemeral.contains(&row), persistent.contains(&row)),
                            );
                        };
                        let things_ = Drivers::Things { by_symbol: false };
                        let given_ = Drivers::Given { by_symbol: false };
                        match (which, taken, seed.as_slice()) {
                            (Read::Symbols, t, [610]) if t == things_ => {
                                note("an instance of a held symbol", (4, -41))
                            }
                            (Read::Held, t, [500]) if t == things_ => {
                                note("a chain place of a given container", (61, 610))
                            }
                            (Read::Held, t, [-590]) if t == things_ => {
                                note("a root place of a given chain place", (1, 10))
                            }
                            (Read::Held, Drivers::Given { by_symbol: true }, [620]) => {
                                named.insert(
                                    "a chain instance of a marked driver not given",
                                    (ephemeral_mark, persistent_mark),
                                );
                            }
                            (Read::Held, Drivers::Given { by_symbol: true }, [620, -620])
                            | (Read::Held, Drivers::Given { by_symbol: false }, [620]) => {
                                assert!(!combined_mark, "every place given, {at}");
                            }
                            (Read::Held, t, [500]) if t == given_ => {
                                assert!(!combined.contains(&(61, 610)), "{at}");
                                named.insert(
                                    "a chain place not given",
                                    (ephemeral_mark, persistent_mark),
                                );
                            }
                            (Read::Held, t, [-590]) if t == given_ => {
                                assert!(!combined.contains(&(1, 10)), "{at}");
                                named.insert(
                                    "a root place not given",
                                    (ephemeral_mark, persistent_mark),
                                );
                            }
                            (Read::Held, t, [500, -590]) if t == given_ => {
                                assert!(!combined_mark, "every place given, {at}");
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    assert!(marks > 10, "the test marked too little: {marks}");
    assert!(read > 300, "the test read too little: {read}");
    // UNDER A SMALL CAP (unit D1, a budget of a few rows), what each read
    // says is missing.  Each
    // half keeps to its own budget, so the halves can keep more than the
    // Combined read and do not always say what it says; each says nothing
    // false: in part, every symbol of the uncapped read is kept, whole,
    // every row of it.  A Combined read that is whole has whole halves, and
    // a read with more symbols than the cap is cut, halves and Combined.
    let mut not_every_instance_read = 0;
    let any = &any;
    for (context, eph) in f.contexts() {
        let visible = eph.visible_ids();
        for seed in &seeds {
            let ids = iids(seed);
            let ids = &ids;
            for (which, by_symbol) in [Read::Held, Read::Symbols, Read::Parents]
                .into_iter()
                .flat_map(|which| [(which, false), (which, true)])
            {
                let taken = Drivers::Things { by_symbol };
                let build_at = |cap: SymbolCap| {
                    move |vis: &EphVisibility| match which {
                        Read::Held | Read::Symbols => has_children_derive(
                            ids,
                            &Traversal::default(),
                            any,
                            None,
                            match which {
                                Read::Held => ChildKeeps::Witnesses,
                                _ => ChildKeeps::Symbols,
                            },
                            taken,
                            cap,
                            vis,
                        ),
                        Read::Parents => has_parents_derive(
                            ids,
                            by_symbol,
                            false,
                            &Traversal::default(),
                            any,
                            None,
                            crate::db_diesel::Bodies::With,
                            cap,
                            None,
                            vis,
                        ),
                    }
                };
                let outcome = |rows: &[Row], cap| derived_ids(rows, cap, &visible, "t").unwrap();
                let uncapped: Vec<Row> = f.rows(build_at(cap)(&EphVisibility::combined(eph))).await;
                let (all, whole) = outcome(&uncapped, cap);
                assert_eq!(whole, CapOutcome::Whole, "uncapped");
                let all: BTreeSet<i64> = all.into_iter().map(|i| i.into()).collect();
                let symbols = |rows: &[Row]| -> BTreeSet<i64> {
                    rows.iter().filter(|r| r.1 != 0).map(|r| r.0).collect()
                };
                let every_symbol = symbols(&uncapped);
                for (limit, budget) in [1, 2, 3].into_iter().flat_map(|l| [(l, 2), (l, 4), (l, 8)])
                {
                    let small = SymbolCap::of_parts(
                        ReadLimit::one_more_than(limit),
                        ReadLimit::rows(budget + 1),
                    );
                    let build = build_at(small);
                    let at = format!(
                        "{which:?} {by_symbol}, cap {limit}, {budget} rows, {context}, {seed:?}"
                    );
                    let combined: Vec<Row> = f.rows(build(&EphVisibility::combined(eph))).await;
                    let mut merged: Vec<Row> = f.rows(build(&EphVisibility::root_only(eph))).await;
                    merged.extend(
                        f.rows::<_, Row>(
                            Index::ephemeral_half(eph, None, &build).expect("members"),
                        )
                        .await,
                    );
                    merged.sort();
                    merged.dedup();
                    for (read, rows) in [("Combined", &combined), ("halves", &merged)] {
                        let (kept, said) = outcome(rows, small);
                        let kept: BTreeSet<i64> = kept.into_iter().map(|i| i.into()).collect();
                        match said {
                            CapOutcome::Whole => assert_eq!(kept, all, "{read} whole, {at}"),
                            CapOutcome::InPart => {
                                not_every_instance_read += 1;
                                assert!(
                                    symbols(rows).is_superset(&every_symbol),
                                    "{read} in part keeps every symbol, {at}"
                                );
                            }
                            CapOutcome::Cut => {}
                        }
                        if every_symbol.len() > limit {
                            assert_eq!(said, CapOutcome::Cut, "{read} past the cap, {at}");
                        }
                    }
                    if outcome(&combined, small).1 == CapOutcome::Whole {
                        assert_eq!(
                            outcome(&merged, small).1,
                            CapOutcome::Whole,
                            "whole halves of a whole read, {at}"
                        );
                    }
                }
            }
        }
    }
    assert!(
        not_every_instance_read > 5,
        "the test was in part too little: {not_every_instance_read}"
    );
    for case in [
        "an instance of a held symbol",
        "a chain place of a given container",
        "a root place of a given chain place",
        "a chain place not given",
        "a root place not given",
        "a chain instance of a marked driver not given",
    ] {
        assert_eq!(
            named.get(case),
            Some(&(true, false)),
            "{case}: the ephemeral half's, not the persistent half's"
        );
    }
    Ok(())
}
