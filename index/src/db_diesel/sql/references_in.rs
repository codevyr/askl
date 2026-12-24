//! REFERENCES IN: what these instances refer to.
//!
//! The given side is a set of instances `P`; what is read is the references
//! that sit in them ([`sits_in`], [`enclosing_join`]), and what comes out is
//! the symbols those references name (and, where an instance is wanted, the
//! instances of those symbols).
//!
//! Every read that walks this relation is here, side by side, each a
//! hand-built variant whose text is part of its plan and of its SQL-cache
//! key.  A variant's text does not change in a refactoring step: the hints
//! below were measured on the kernel and the suite cannot see them.
//!
//! | Variant | For | Hint, and why |
//! |---|---|---|
//! | [`build_children_query`] | the children family (`select_children`) and the derive of children (`find_child_instance_ids`) | no measured reason recorded for the builder itself |
//! | [`children_in_scope`] | the scope of a children read: the referenced symbol has an instance in the scope | `+ 0` ([`Hint::FilterOnly`]): the plan starts from the parents; `{ "device" }` 12.9 s to 25 ms, `macro { "task_struct" }` 89 ms to 8 ms.  The scope's instances are named ([`super::relation::Targets::Instances`]): its callers hold ids only (a neighbour's or a probe's); bound symbols measured faster in the family read (2026-12-01, kernel: 56 statements 2.2 s to 1.1 s, none slower) but slower in the derive (`file("…/bt-bmc.c") { }` 3 to 13 ms) and for an empty scope (5 to 43 ms) |
//! | [`refs_children_of_expr`] | scope resolution (`resolve_filter_to_ids`): the instances the parents refer to | the target as a JOIN of its instances (`si.symbol = sr.to_symbol`); a pre-filter that reads no test; no measured reason recorded |
//! | [`role_body`] | the counted walk from a parent (`read/count.rs`) | MATERIALIZED: as an IN-subquery one probe inside `mod("amdgpu") { macro { func } }` took 11,153 ms to return 0 rows |
//! | [`walk_referred_pairs`] | a compiled core's extent walk (`read/compiled.rs`) | the role's text with the seed instance kept: the core keeps a statement's rows from the pairs that survive, where testing the module's 931 instances back against 23,231 walked symbols took 21.6 million probes and 16.9 s (`mod("amdgpu") { some func }`, kernel, A4b) |
//! | [`prefix_pairs_from_rows`] | a compiled core's leaf tested per row (unit A4f, `read/compiled.rs`), the references arm of the first round | each row's first `k + 1` references as pairs, their symbols tested afterwards once each: `mod("amdgpu") { some mod }` 621 -> 335 ms against testing each reference as it streams (326,689 lookups) |
//! | [`lateral_test`] | a compiled core's test of candidates against a parent whose rows are known (`read/compiled.rs`) | once per distinct candidate symbol, `LATERAL (… LIMIT 1)`, from the symbol: a plain `EXISTS` hashed every reference the neighbour makes (823,002 for a module), a lateral over the base tables took 6.5 s for what this answers in 0.1 s |
//! | [`ask_inside`], [`ask_answer`] | `which_relate`, read from the parents | the references inside the parents, from `(from_object, dfs_enter)`; the 823,002 inside `mod("amdgpu")` in 212 ms |
//! | [`find_edges_relations`], [`EdgesBetween`] | the reference edges among an answer (`find_edges_between`) | the candidates MATERIALIZED (~141K rows scanned to ~2.7K, ~1000x on the empty-eph case); at most two targets per symbol (a module with 931 instances made an 865,830-row self-join, 3.4M buffer hits for 191 edges); the smaller side, from two bounded counts (UE2: the extents, or the target symbols by `to_symbol` and per object): `mod("amdgpu") { has func("amdgpu_device_init") }` 845,298 references read for one edge, 252 ms to 3 ms (kernel, h9) |
//! | [`occurrences_page_sql`], [`occurrences_count_sql`] | fetch-more: the references out of one symbol, a page and a capped count | the source instances walked in id order, each one's references by a LATERAL: 3 ms for the worst hub node against 2.9 s for the `DISTINCT ON` form |
//! | [`edge_occurrences_page_sql`] | fetch-more: the call sites of one edge | `DISTINCT ON` the place in the text; no measured reason recorded |
//!
//! The agreement test (`tests` below) runs every variant on one fixture and
//! checks that they answer the same references wherever their domains
//! overlap.

use diesel::pg::Pg;
use diesel::prelude::*;
use diesel::query_builder::{
    AstPass, BoxedSelectStatement, FromClause, Query, QueryFragment, QueryId,
};

use super::fragments::{
    enclosing_join, has_body, has_body_column, parent_decls_hold_the_reference, parent_decls_on,
    sits_in, Hint, RefRow,
};
use super::mixins::{
    ChildrenQuery, EphSqlFragment, EphVisibility, PARENT_DECLS_ALIAS, PARENT_SYMBOLS_ALIAS,
};
use super::reference_test::{and_passes, under_test};
use super::relation::{hashed_in, InstanceSet, Relation, RelationName, Spliced};
use super::AskSide;
use crate::edge::RefTest;
use crate::models_diesel::{Object, Symbol, SymbolRef};
use crate::symbols::SymbolInstanceId;

/// What the `parents` instances refer to: one row per reference and enclosing
/// declaration (see `ChildSelectionTuple`).  Both readers of the relation go
/// through it -- the children family in [`Index::find_symbol`] and the derive
/// read in [`Index::find_child_instance_ids`] -- so what a statement derives
/// and what it is narrowed by cannot disagree, under whatever test they read.
///
/// [`Index::find_symbol`]: crate::db_diesel::Index::find_symbol
/// [`Index::find_child_instance_ids`]: crate::db_diesel::Index::find_child_instance_ids
pub(crate) fn build_children_query(
    parents: &InstanceSet,
    test: RefTest,
    vis: &EphVisibility,
) -> ChildrenQuery<'static> {
    use crate::schema_diesel::*;

    let parent_decls = PARENT_DECLS_ALIAS;
    let parent_symbols = PARENT_SYMBOLS_ALIAS;

    let query = symbol_refs::dsl::symbol_refs
        .inner_join(symbols::dsl::symbols.on(symbol_refs::dsl::to_symbol.eq(symbols::id)))
        .inner_join(parent_decls.on(parent_decls_on()))
        // Descendants by DFS interval; ranges cannot order what a macro
        // generates, since it all shares one extent.
        .filter(parent_decls_hold_the_reference())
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
        // The layers of every table, rendered by the partition token: the
        // canonical and aliased tables are its members, the declaration's
        // object is at the roots.
        .filter(vis.pred("symbol_refs.layer"))
        .filter(vis.pred("symbols.layer"))
        .filter(vis.pred("parent_decls.layer"))
        .filter(vis.pred("parent_symbols.layer"))
        .filter(vis.object_pred("objects.layer"))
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
pub(crate) fn children_in_scope(
    scope: &InstanceSet,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::Bool> {
    EphSqlFragment::<diesel::sql_types::Bool>::builder()
        .targets_symbols_of("symbol_refs", "si2", scope.into(), vis, Hint::FilterOnly)
        .build()
}

/// REFS semi-join: rows whose instance is a CHILD (callee) of any of the
/// given parent instances.  Used by scope resolution.
///
/// What it yields is a SCOPE, a pre-filter for a side read that attributes
/// each reference itself: a looser test here could widen that scope and not
/// change an answer, which is why no test fails if this site alone forgets
/// the relation rule.  It reads the shared definition all the same, so there
/// is one.
pub(crate) fn refs_children_of_expr(
    parents: &InstanceSet,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::Bool> {
    EphSqlFragment::<diesel::sql_types::Bool>::builder()
        .sql(format!(
            "symbol_instances.id IN (\
                SELECT si.id FROM index.symbol_refs sr \
                JOIN index.symbol_instances si ON si.symbol = sr.to_symbol {} WHERE ",
            enclosing_join(RefRow::stored("sr"), "index.symbol_instances", "pd")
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

// ============================================================================
// The edges between a set of instances (`find_edges_between`)
// ============================================================================

use diesel::sql_types::{BigInt, Int4range, Integer, SmallInt};

/// The steps of `find_edges_between`: the reference edges among the
/// instances `source_ids`, read from THE SMALLER SIDE (unit UE2,
/// `docs/consortium-query-algebra/18-edge-read.md`, "h9").  The outer query
/// is [`EdgesBetween`], over the step `raw`.
///
/// An edge is a reference that sits in one candidate (`from_inst`,
/// [`sits_in`]) and names the symbol of another (`to_inst`, one of
/// [`EdgeTargets`]).  There are two ways in, and which visits fewer rows
/// depends on the answer:
///
/// - THE EXTENTS: every reference inside every candidate, joined to the
///   targets by symbol.  A container's place spans a whole file, so the 931
///   places of `mod("amdgpu")` hold 845,298 references, for one edge to
///   `amdgpu_device_init` (252 ms, kernel).
/// - THE SYMBOLS: the references to each target symbol, joined to the
///   candidates on their object.  A hub names thousands (`u32`: 293,217),
///   so a symbol with more references than the candidates have objects
///   (HEAVY) is read by one probe per (symbol, object) on
///   `symbol_refs_layer_uq (to_symbol, from_object, …)` instead, and only
///   the others (LIGHT) by `to_symbol`.  This is
///   [`super::references_to::smaller_side_test`]'s rule, per symbol.
///
/// So the statement counts first, in steps:
///
/// - `tcount`: per target symbol its references, up to `|objects| + 1`
///   (index only); `tcost` = `T`, the sum of `min(k, |objects|)`: the rows
///   the symbols side visits;
/// - `ecost` = `E`, the references in the extents, counted as the extents
///   arm reads them, up to `T + 1`;
/// - `side`: the extents when `E <= T`, else the symbols.
///
/// The counts are decisions, never cuts: past a bound a count says only
/// "the other side is not larger", and the side taken is read whole.  Both
/// sides are complete edge reads (`raw`, one arm each, behind a one-time
/// filter on `side`), under the one `DISTINCT ON` and per-source cap of
/// [`EdgesBetween`]: the rows are those of the extents read, row for row
/// (the agreement test below).  `|objects|` and the target symbols are
/// those of the candidates the instance members admit.
///
/// THE STEPS ARE MATERIALIZED AND BOTH ARMS COMPLETE, which is what keeps
/// the plans: two drafts fed the extents through the symbols arm's tail,
/// and the misestimated rows of a step made a nested loop over `targets`
/// (`field("ops") { }` 436 ms).  The heavy probe's `OFFSET 0` keeps it a
/// probe: without it the planner flattened it into a scan by `to_symbol`
/// (36,755 rows for `kfree`) or by `from_object` (2.2 M).  An `E` counted
/// without the relation and layer conditions took the wrong side
/// (`bt-bmc.c { type }`: 10,486 counted against 658 read; 23 ms against
/// 3 ms).
///
/// THE LAYERS.  The partition's members are those of the read from the
/// extents, in its order: the reference, the instance it sits in, the
/// instance it ends on.  `symbol_refs` is read in five places (`tcount`,
/// `ecost`, the light and heavy reads and the extents arm), each the one
/// member "the reference", each under its condition; so in the arm driven
/// by the reference every count and read is of the chain's references, and
/// the side is chosen on them.  The instances' conditions
/// ([`EphVisibility::step_member`]) narrow `objs` and `ecost` (the source)
/// and `tsyms` (the target) as they narrow the arms.
pub(crate) fn find_edges_relations(
    source_ids: Vec<SymbolInstanceId>,
    vis: &EphVisibility,
) -> Vec<Relation> {
    edges_relations(source_ids, vis, EdgeSide::DECIDED)
}

/// Which side the edge read takes, as the conditions its arms are behind:
/// [`Self::DECIDED`] in the engine, a side forced in the tests.
#[derive(Debug, Clone, Copy)]
pub(super) struct EdgeSide {
    /// The extents arm runs (the symbols arm under `NOT`).
    extents: &'static str,
    /// A row `t` of `tcount` is read by `to_symbol`.
    light: &'static str,
    /// A row `t` of `tcount` is read by one probe per object.
    heavy: &'static str,
}

impl EdgeSide {
    /// The side the counts decide.
    pub(super) const DECIDED: Self = Self {
        extents: "(SELECT extent FROM side)",
        light: "t.k <= (SELECT n FROM nobj)",
        heavy: "t.k > (SELECT n FROM nobj)",
    };
    /// The extents, whatever the counts.
    #[cfg(test)]
    pub(super) const EXTENTS: Self = Self {
        extents: "TRUE",
        light: "FALSE",
        heavy: "FALSE",
    };
    /// Every target symbol by `to_symbol`.
    #[cfg(test)]
    pub(super) const LIGHT: Self = Self {
        extents: "FALSE",
        light: "TRUE",
        heavy: "FALSE",
    };
    /// Every target symbol by one probe per object.
    #[cfg(test)]
    pub(super) const HEAVY: Self = Self {
        extents: "FALSE",
        light: "FALSE",
        heavy: "TRUE",
    };
}

/// The columns of a `symbol_refs` row `sr` that the symbols arm reads
/// ([`sits_in`] and the edge's own).
const TREF_COLUMNS: &str = "sr.id, sr.to_symbol, sr.from_object, sr.from_offset_range, \
     sr.layer, sr.dfs_enter, sr.nesting_level, sr.relation, sr.roles";

/// The columns of an edge row (`raw`), from a reference `sr`, the instance
/// it sits in `from_inst` and the one it ends on `to_inst`; in the order of
/// [`FindEdgesRowSqlType`].
const EDGE_COLUMNS: &str = "sr.id AS ref_id, sr.to_symbol, sr.from_object, \
     sr.from_offset_range, to_inst.id AS to_instance_id, from_inst.id AS from_instance_id, \
     sr.layer AS sr_layer, from_inst.layer AS from_layer, to_inst.layer AS to_layer, \
     sr.roles, sr.relation";

/// [`find_edges_relations`] with the side given.
pub(super) fn edges_relations(
    source_ids: Vec<SymbolInstanceId>,
    vis: &EphVisibility,
    side: EdgeSide,
) -> Vec<Relation> {
    type Cond = EphSqlFragment<diesel::sql_types::Bool>;
    // The members, in the order the read from the extents counted them.
    let reference: Cond = vis.pred("sr.layer");
    let from: Option<Cond> = vis.step_member("from_inst.layer");
    let to: Option<Cond> = vis.step_member("to_inst.layer");
    // `text AND cond`, `text WHERE cond`: a member's condition where the
    // instantiation renders one.
    let and = |s: Spliced, cond: &Option<Cond>| match cond {
        Some(c) => s.sql(" AND ").part(c.clone()),
        None => s,
    };
    let filtered = |s: Spliced, cond: &Option<Cond>| match cond {
        Some(c) => s.sql(" WHERE ").part(c.clone()),
        None => s,
    };
    let inside = sits_in("sr", "from_inst");
    let EdgeSide {
        extents,
        light,
        heavy,
    } = side;

    let tsyms = filtered(
        Spliced::new().sql("SELECT DISTINCT to_inst.symbol FROM targets to_inst"),
        &to,
    );
    let objs = filtered(
        Spliced::new().sql("SELECT DISTINCT from_inst.object_id FROM candidates from_inst"),
        &from,
    );
    let tcount = Spliced::new()
        .sql(
            "SELECT t.symbol, (SELECT count(*) FROM (SELECT 1 FROM index.symbol_refs sr \
             WHERE sr.to_symbol = t.symbol AND ",
        )
        .part(reference.clone())
        .sql(" LIMIT (SELECT n FROM nobj) + 1) x) AS k FROM tsyms t");
    let ecost = and(
        Spliced::new()
            .sql(format!(
                "SELECT count(*) AS e FROM (SELECT 1 FROM candidates from_inst \
                 JOIN index.symbol_refs sr ON {inside} WHERE "
            ))
            .part(reference.clone()),
        &from,
    )
    .sql(" LIMIT (SELECT t FROM tcost) + 1) x");
    let tref = Spliced::new()
        .sql(format!(
            "(SELECT {TREF_COLUMNS} FROM tcount t \
             JOIN index.symbol_refs sr ON sr.to_symbol = t.symbol WHERE {light} AND "
        ))
        .part(reference.clone())
        .sql(format!(
            " AND NOT {extents}) UNION ALL (SELECT r.* FROM tcount t CROSS JOIN objs o \
             CROSS JOIN LATERAL (SELECT {TREF_COLUMNS} FROM index.symbol_refs sr \
             WHERE sr.to_symbol = t.symbol AND sr.from_object = o.object_id AND "
        ))
        .part(reference.clone())
        .sql(format!(" OFFSET 0) r WHERE {heavy} AND NOT {extents})"));
    let from_extents = Spliced::new()
        .sql(format!(
            "(SELECT {EDGE_COLUMNS} FROM candidates from_inst \
             JOIN index.symbol_refs sr ON {inside} \
             JOIN targets to_inst ON to_inst.symbol = sr.to_symbol \
             WHERE from_inst.id != to_inst.id AND "
        ))
        .part(reference);
    let from_extents = and(and(from_extents, &from), &to).sql(format!(" AND {extents})"));
    let from_symbols = Spliced::new().sql(format!(
        " UNION ALL (SELECT {EDGE_COLUMNS} FROM tref sr \
         JOIN candidates from_inst ON {inside} \
         JOIN targets to_inst ON to_inst.symbol = sr.to_symbol \
         WHERE from_inst.id != to_inst.id"
    ));
    let raw = and(and(from_symbols, &from), &to).sql(format!(" AND NOT {extents})"));

    vec![
        Relation::new("candidates", find_edges_candidates(source_ids, vis)),
        Relation::new("targets", EdgeTargets),
        Relation::new("tsyms", tsyms),
        Relation::new("objs", objs),
        Relation::new("nobj", Spliced::new().sql("SELECT count(*) AS n FROM objs")),
        Relation::new("tcount", tcount),
        Relation::new(
            "tcost",
            Spliced::new()
                .sql("SELECT coalesce(sum(least(k, (SELECT n FROM nobj))), 0) AS t FROM tcount"),
        ),
        Relation::new("ecost", ecost),
        Relation::new(
            "side",
            Spliced::new().sql("SELECT (SELECT e FROM ecost) <= (SELECT t FROM tcost) AS extent"),
        ),
        Relation::new("tref", tref),
        Relation::new("raw", Spliced::new().part(from_extents).part(raw)),
    ]
}

fn find_edges_candidates(
    source_ids: Vec<SymbolInstanceId>,
    vis: &EphVisibility,
) -> BoxedSelectStatement<
    'static,
    (
        BigInt,
        BigInt,
        Integer,
        Int4range,
        BigInt,
        BigInt,
        BigInt,
        Integer,
    ),
    FromClause<crate::schema_diesel::symbol_instances::table>,
    Pg,
> {
    use crate::schema_diesel::symbol_instances;
    symbol_instances::table
        .filter(symbol_instances::id.eq_any(source_ids))
        // Subquery position: the candidate set feeds BOTH edge endpoints.
        // In an ephemeral arm it must contain persistent AND eph rows (a
        // mixed edge pairs them); the outer query's member conditions make
        // the halves disjoint at the edge level, not here.
        .filter(vis.subquery_pred("symbol_instances.layer"))
        .select((
            symbol_instances::id,
            symbol_instances::symbol,
            symbol_instances::object_id,
            symbol_instances::offset_range,
            symbol_instances::layer,
            // The edges query joins refs by DFS interval, so `candidates` has
            // to carry it.  Without these two the join could not resolve
            // from_inst.dfs_enter and the query returned no edges at all.
            symbol_instances::dfs_enter,
            symbol_instances::dfs_exit,
            // A relation row belongs to the candidate one level above it
            // (`attribution::belongs_to`), so the level comes along as well.
            symbol_instances::nesting_level,
        ))
        .into_boxed::<Pg>()
}

/// Result-row `SqlType` for [`EdgesBetween`].
/// Matches the column order in `ImplicitEdge`.
pub(crate) type FindEdgesRowSqlType = (
    BigInt,    // ref_id
    BigInt,    // to_symbol
    Integer,   // from_object
    Int4range, // from_offset_range
    BigInt,    // to_instance_id
    BigInt,    // from_instance_id
    BigInt,    // sr_layer
    BigInt,    // from_layer
    BigInt,    // to_layer
    SmallInt,  // roles
    SmallInt,  // relation
);

/// The instances an edge may end on: at most two per symbol of `candidates`.
///
/// `to_inst` contributes only its id (as the edge's target instance) and its
/// layer; `DISTINCT ON (from_inst.id, sr.id)` then throws away every row but
/// the one with the smallest `to_inst.id`.  Joining ALL co-instances of the
/// target symbol to discard all but one is quadratic in exactly the shape
/// this codebase produces: a module symbol with 931 instances made this an
/// 865,830-row self-join and 3.4M buffer hits to return 191 edges.
///
/// Two rows per symbol are provably enough to pick that winner:
///   * `from_inst.id != to_inst.id` can eliminate at most ONE row
///     (`from_inst` is a single row), so the winner is the smallest id or the
///     second smallest;
///   * the layer condition on `to_inst` eliminates root to_insts only (the
///     ephemeral arm whose driver is the target holds it to the chain; every
///     other instantiation admits all of `candidates`), and root ids are
///     positive while eph ids are negative -- so roots sort last, and if the
///     two smallest are roots then every later row is a root as well and is
///     eliminated with them.
/// Either way the surviving minimum is within `rn <= 2`.
struct EdgeTargets;

impl QueryFragment<Pg> for EdgeTargets {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Pg>) -> diesel::QueryResult<()> {
        out.push_sql(
            "SELECT symbol, id, layer FROM ( \
                 SELECT symbol, id, layer, \
                        row_number() OVER (PARTITION BY symbol ORDER BY id) AS rn \
                 FROM candidates \
             ) ranked WHERE rn <= 2",
        );
        Ok(())
    }
}

/// The outer query of `find_edges_between`, over the step `raw` of
/// [`find_edges_relations`]: one row per (source instance, reference), the
/// target the smallest instance id (`DISTINCT ON`), and with the per-source
/// cap the first `edge_limit` by `ref_id`, so the shown edges are a stable
/// prefix for "more references" to page (an assembly cap, not a cut read).
/// The order costs nothing extra: the sort serves the `DISTINCT ON` too.
///
/// Raw SQL: no Diesel model matches its projection (DISTINCT ON + custom
/// column aliases).  Its layers are the steps' (the members are rendered
/// there); its one bind, the cap, goes through `push_bind_param`.
///
/// Result loads as `Vec<ImplicitEdge>` via the positional `Queryable` derive
/// on `ImplicitEdge`; the `SqlType` is [`FindEdgesRowSqlType`].
pub(crate) struct EdgesBetween {
    /// E1 assembly cap: `Some(edge_cap + 1)` bounds out-edges per source node
    /// (the `+1` is the sentinel that lets the caller tell "exactly cap" from
    /// "more than cap"); `None` disables it entirely.  Assembly capping, not
    /// soundness: hitting it never flags a selection, only records the node
    /// as paginable.
    edge_limit: Option<i64>,
}

impl EdgesBetween {
    pub(crate) fn new(edge_limit: Option<i64>) -> Self {
        Self { edge_limit }
    }
}

impl QueryId for EdgesBetween {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl Query for EdgesBetween {
    type SqlType = FindEdgesRowSqlType;
}

impl QueryFragment<Pg> for EdgesBetween {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Pg>) -> diesel::QueryResult<()> {
        const COLUMNS: &str = "ref_id, to_symbol, from_object, from_offset_range, \
             to_instance_id, from_instance_id, sr_layer, from_layer, to_layer, roles, relation";
        const DISTINCT: &str = "SELECT DISTINCT ON (from_instance_id, ref_id)";
        const ORDER: &str = "ORDER BY from_instance_id, ref_id, to_instance_id";
        match &self.edge_limit {
            // E1: each source node keeps at most `edge_cap + 1` edges.
            Some(limit) => {
                out.push_sql(&format!(
                    "SELECT {COLUMNS} FROM ( SELECT de.*, row_number() OVER \
                     (PARTITION BY de.from_instance_id ORDER BY de.ref_id) AS edge_rn \
                     FROM ( {DISTINCT} * FROM raw {ORDER}) de ) ranked \
                     WHERE ranked.edge_rn <= "
                ));
                out.push_bind_param::<diesel::sql_types::BigInt, _>(limit)?;
                out.push_sql(" ORDER BY ranked.from_instance_id, ranked.ref_id");
            }
            None => out.push_sql(&format!("{DISTINCT} {COLUMNS} FROM raw {ORDER}")),
        }
        Ok(())
    }
}

/// What a walk from a parent reads, as the body of a relation: the symbols
/// referred to from within `seed`, as `symbol`.  A relation of its own,
/// MATERIALIZED: as an IN-subquery the planner gets no length for the bound
/// array and proves emptiness the slow way.
pub(crate) fn role_body(
    seed: &InstanceSet,
    test: RefTest,
    vis: &EphVisibility,
) -> Box<dyn diesel::query_builder::QueryFragment<Pg> + Send> {
    let builder = EphSqlFragment::<diesel::sql_types::BigInt>::builder();
    Box::new(
        builder
            .sql(format!(
                "SELECT sr.to_symbol AS symbol FROM index.symbol_refs sr {} WHERE ",
                enclosing_join(RefRow::stored("sr"), "index.symbol_instances", "pd")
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

/// A compiled core's extent walk (unit A4b, `read/compiled.rs`):
/// [`role_body`]'s text with the seed instance kept, as `(near, near_symbol,
/// near_thing, symbol)`: the instance of `seed` a reference sits in, its
/// symbol and its thing (`EphSqlBuilder::thing_in`: 0 for every row when the
/// seed's statement says `symbol`, `near_by_symbol`), and the symbol the
/// reference names.  One row per reference, as the role, so the walk's
/// budget counts what it counted.  The seed instance is the line's parent
/// end and starts it only with a body ([`has_body`], unit BE); where the
/// seed says `symbol`, only when its symbol has one (unit BS): the seed's
/// rows, a step of the read, say so in their column [`has_body_column`].
///
/// `facts` (unit PA2): each row also carries the reference's `roles` and
/// `relation`, what a line decided on the pair aggregates per pair
/// (`pair_verdict`); without it the text is the one it always was.
pub(crate) fn walk_referred_pairs(
    seed: &InstanceSet,
    test: RefTest,
    near_by_symbol: bool,
    facts: bool,
    vis: &EphVisibility,
) -> Box<dyn diesel::query_builder::QueryFragment<Pg> + Send> {
    let builder = EphSqlFragment::<diesel::sql_types::BigInt>::builder();
    let starts = match seed {
        InstanceSet::Of(rows) if near_by_symbol => hashed_in(
            "pd.id",
            &format!("SELECT r.id FROM {rows} r WHERE {}", has_body_column("r")),
        ),
        _ => has_body("pd"),
    };
    Box::new(
        builder
            .sql("SELECT pd.id AS near, pd.symbol AS near_symbol, ")
            .thing_in("pd", near_by_symbol)
            .sql(format!(
                " AS near_thing, sr.to_symbol AS symbol{} FROM index.symbol_refs sr {} WHERE {} AND ",
                if facts {
                    ", sr.roles AS roles, sr.relation AS relation"
                } else {
                    ""
                },
                enclosing_join(RefRow::stored("sr"), "index.symbol_instances", "pd"),
                starts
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

/// A COMPILED CORE'S PER-ROW TEST ALONG THE REFERENCES (unit A4f,
/// `read/compiled.rs`, "a `some` leaf is tested, not walked"): for each row
/// `c` of `rows` (a step with the columns every compiled step has) that
/// passes `gate` (a condition on `c`), the first `per_row + 1` references
/// `test` admits that sit in it ([`sits_in`]: a relation row only in the
/// declaration it sits directly in), in index order (no `ORDER BY`), as
/// `(near, symbol)`.  Every row of `rows` is read, not only the outermost:
/// a relation row of an inner row is not one of the row around it.  The
/// symbols are tested afterwards, set at a time (each distinct symbol
/// once), by the caller: a row whose prefix holds a symbol of the leaf is a
/// match, one whose prefix ran out before `per_row + 1` holds none, and the
/// rest are undecided.
///
/// Measured (kernel, dev, unit A4f, hand spelling, third of three `EXPLAIN
/// (ANALYZE, BUFFERS)`, JIT taken out): `mod("amdgpu") { some mod }`, no
/// module inside it, 326,689 references read in prefixes: testing each
/// reference's symbol as it streamed (stopping at a row's first match) took
/// 621 ms, the pairs with their symbols tested once each 335 ms: a lookup
/// per reference against one per distinct symbol.  The whole compiled read
/// in the engine: 332 ms (the walk's request 0.31 s, unchanged).
pub(crate) fn prefix_pairs_from_rows(
    rows: &RelationName,
    gate: &str,
    per_row: u64,
    test: RefTest,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(format!(
            "SELECT c.id AS near, x.symbol AS symbol FROM {rows} c CROSS JOIN LATERAL \
             (SELECT sr.to_symbol AS symbol FROM index.symbol_refs sr WHERE {} AND ",
            sits_in("sr", "c")
        ))
        .eph_visibility("sr.layer", vis)
        .sql(format!(
            "{} LIMIT {}) x WHERE {gate}",
            and_passes("sr", test),
            per_row.saturating_add(1)
        ))
        .build()
}

/// The test against a parent whose rows are known, as the body of a relation:
/// the symbols of `candidates` that a reference inside `extents_name` (the
/// neighbour's extents) names, as `symbol`: an extent with a body (unit BE,
/// the column [`has_body_column`] of `extents_name`).
pub(crate) fn lateral_test(
    candidates: &RelationName,
    extents_name: &RelationName,
    test: RefTest,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    // The neighbour refers to the candidate's SYMBOL: asked once per
    // symbol, from the symbol (the one indexed way in).
    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(format!(
            "SELECT d.symbol AS symbol FROM (SELECT DISTINCT symbol FROM {candidates}) d \
             CROSS JOIN LATERAL (SELECT 1 FROM index.symbol_refs sr {around} WHERE {body} AND ",
            around = enclosing_join(RefRow::stored("sr"), &extents_name.to_string(), "n"),
            body = has_body_column("n")
        ))
        .eph_visibility("sr.layer", vis)
        .sql(format!(
            " AND sr.to_symbol = d.symbol{} LIMIT 1) hit",
            and_passes("sr", test)
        ))
        .build()
}

/// `which_relate`'s bounded read from the parents: the references `test`
/// admits that sit in the relation `ask_parents` of the same statement, as
/// `(id, symbol)`: the parent and the symbol named.
pub(crate) fn ask_inside(
    test: RefTest,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(format!(
            "SELECT p.id AS id, t.to_symbol AS symbol \
             FROM ask_parents p JOIN index.symbol_refs t ON {} WHERE {} AND ",
            sits_in("t", "p"),
            has_body_column("p")
        ))
        .eph_visibility("t.layer", vis)
        .sql(and_passes("t", test))
        .build()
}

/// The rows `which_relate` wants, from the references of [`ask_inside`]:
/// the parents that refer to a child's symbol, or the children
/// (`ask_children`) whose symbol a parent refers to.  `complete` is the
/// read's completeness test as a conjunct, or nothing.
pub(crate) fn ask_answer(want: AskSide, complete: &str) -> String {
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

/// The page of `Index::find_symbol_references`: the references out of the
/// instances of one symbol (`$1`), one row per occurrence, strictly after the
/// cursor `($3, $4)`, at most `$5`, under the visible layers `$2`, the
/// objects at the visible roots `$6`.  The source instances are walked in id
/// order and each one's references by a LATERAL (the streaming shape
/// `references.rs` measures).
pub(crate) fn occurrences_page_sql() -> String {
    format!(
        "SELECT page.ref_id, page.from_instance_id, page.to_symbol, \
                ts.name AS to_symbol_name, ti.id AS to_instance_id, \
                page.from_object, o.filesystem_path AS path, \
                o.project_id::text AS project_id, page.from_offset_range, \
                page.roles, page.relation, ts.symbol_type AS to_symbol_type \
         FROM ( \
           SELECT sr.id AS ref_id, sr.to_symbol, sr.from_object, \
                  sr.from_offset_range, from_inst.id AS from_instance_id, \
                  sr.roles, sr.relation \
           FROM ( \
             SELECT si.id, si.object_id, si.offset_range, si.dfs_enter, si.dfs_exit, \
                    si.nesting_level \
             FROM index.symbol_instances si \
             WHERE si.symbol = $1 AND si.layer = ANY($2) AND si.id >= $3 \
             ORDER BY si.id \
           ) from_inst \
           CROSS JOIN LATERAL ( \
             SELECT min(sr.id) AS id, sr.to_symbol, sr.from_object, sr.from_offset_range, \
                    bit_or(sr.roles) AS roles, max(sr.relation) AS relation \
             FROM index.symbol_refs sr \
             WHERE {inside} \
               AND sr.layer = ANY($2) \
             GROUP BY sr.to_symbol, sr.from_object, sr.from_offset_range \
             HAVING from_inst.id > $3 OR min(sr.id) > $4 \
             ORDER BY min(sr.id) \
           ) sr \
           ORDER BY from_inst.id, sr.id \
           LIMIT $5 \
         ) page \
         LEFT JOIN LATERAL ( \
           SELECT ti.id FROM index.symbol_instances ti \
           WHERE ti.symbol = page.to_symbol AND ti.layer = ANY($2) \
             AND ti.id != page.from_instance_id \
           ORDER BY ti.id LIMIT 1 \
         ) ti ON true \
         JOIN index.symbols ts ON ts.id = page.to_symbol AND ts.layer = ANY($2) \
         JOIN index.objects o ON o.id = page.from_object AND o.layer = ANY($6) \
         ORDER BY page.from_instance_id, page.ref_id",
        inside = sits_in("sr", "from_inst"),
    )
}

/// The capped count of `Index::count_symbol_references`: the occurrences
/// out of the instances of one symbol (`$1`), at most `$3`, under the
/// visible layers `$2`; the shape of [`occurrences_page_sql`].
pub(crate) fn occurrences_count_sql() -> String {
    format!(
        "SELECT count(*) AS n FROM ( \
           SELECT 1 \
           FROM ( \
             SELECT si.id, si.object_id, si.offset_range, si.dfs_enter, si.dfs_exit, \
                    si.nesting_level \
             FROM index.symbol_instances si \
             WHERE si.symbol = $1 AND si.layer = ANY($2) \
             ORDER BY si.id \
           ) from_inst \
           CROSS JOIN LATERAL ( \
             SELECT DISTINCT sr.to_symbol, sr.from_offset_range \
             FROM index.symbol_refs sr \
             WHERE {inside} \
               AND sr.layer = ANY($2) \
           ) sr \
           LIMIT $3 \
         ) c",
        inside = sits_in("sr", "from_inst"),
    )
}

/// The page of `Index::find_edge_occurrences`: the references to one symbol
/// (`$3`) out of the instances of another (`$1`), one row per place in the
/// text, strictly after the display cursor `($4, $5, $6)`, at most `$7`,
/// under the visible layers `$2`, the objects at the visible roots `$8`,
/// each with its witness.
pub(crate) fn edge_occurrences_page_sql() -> String {
    format!(
        "SELECT occ.ref_id, occ.from_instance_id, \
                occ.from_object, o.filesystem_path AS path, \
                o.project_id::text AS project_id, occ.from_offset_range, \
                occ.roles, occ.relation, target.symbol_type AS to_symbol_type, \
                witness.object AS witness_object, witness.path AS witness_path, \
                occ.witness_range, occ.witness_sites \
         FROM ( \
           SELECT DISTINCT ON (sr.from_object, sr.from_offset_range) \
                  sr.id AS ref_id, from_inst.id AS from_instance_id, \
                  sr.from_object, sr.from_offset_range, sr.roles, sr.relation, \
                  sr.witness_object_local_id, sr.witness_range, sr.witness_sites \
           FROM ( \
             SELECT si.id, si.object_id, si.offset_range, si.dfs_enter, si.dfs_exit, \
                    si.nesting_level \
             FROM index.symbol_instances si \
             WHERE si.symbol = $1 AND si.layer = ANY($2) \
           ) from_inst \
           CROSS JOIN LATERAL ( \
             SELECT sr.id, sr.from_object, sr.from_offset_range, sr.roles, sr.relation, \
                    sr.witness_object_local_id, sr.witness_range, sr.witness_sites \
             FROM index.symbol_refs sr \
             WHERE {inside} \
               AND sr.layer = ANY($2) \
               AND sr.to_symbol = $3 \
           ) sr \
           ORDER BY sr.from_object, sr.from_offset_range, sr.id \
         ) occ \
         JOIN index.objects o ON o.id = occ.from_object AND o.layer = ANY($8) \
         JOIN index.symbols target ON target.id = $3 AND target.layer = ANY($2) \
         LEFT JOIN LATERAL ( \
           SELECT wo.id AS object, wo.filesystem_path AS path \
           FROM index.objects wo \
           WHERE wo.project_id = o.project_id \
             AND wo.local_id = occ.witness_object_local_id \
             AND wo.layer = ANY($8) \
           ORDER BY wo.id \
           LIMIT 1 \
         ) witness ON TRUE \
         WHERE (occ.from_object, lower(occ.from_offset_range), occ.ref_id) > ($4, $5, $6) \
         ORDER BY occ.from_object, lower(occ.from_offset_range), occ.ref_id \
         LIMIT $7",
        inside = sits_in("sr", "from_inst"),
    )
}

/// THE VARIANTS OF "REFERENCES IN" AGREE.  On the fixture of
/// [`super::agreement`], for each set of instances and each reference test,
/// every variant answers the references inside the set, projected to what
/// they have in common, and the same set: the family read is the reference,
/// and each other variant is compared with it where their domains overlap.
///
/// Not compared: `refs_children_of_expr` under a narrower test, because it
/// reads none (a pre-filter, see its doc), and the edges and the fetch-more
/// reads under one, because they take none; all three are compared under
/// every reference.
#[cfg(test)]
mod agreement {
    use super::super::agreement::{database, extents, iids, set, with, Fixture};
    use super::super::relation::With;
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

    /// The sets of instances that refer: one function, a file with a
    /// function in it twice over, declarations across the two layers, the
    /// sources of relation rows, the directory around a whole header, none.
    fn seeds() -> Vec<Vec<i64>> {
        vec![
            vec![610],
            vec![600, 610, 610],
            vec![620, -620, 20],
            vec![60, 80, 100],
            vec![500],
            vec![],
        ]
    }

    fn range(r: &(std::ops::Bound<i32>, std::ops::Bound<i32>)) -> (i32, i32) {
        use std::ops::Bound::*;
        let lower = match r.0 {
            Included(v) => v,
            Excluded(v) => v + 1,
            Unbounded => i32::MIN,
        };
        let upper = match r.1 {
            Included(v) => v + 1,
            Excluded(v) => v,
            Unbounded => i32::MAX,
        };
        (lower, upper)
    }

    type Family = Vec<(Symbol, Symbol, SymbolInstance, SymbolRef, Object)>;

    #[tokio::test(flavor = "current_thread")]
    async fn every_variant_of_references_in_agrees() -> anyhow::Result<()> {
        let docker = testcontainers::clients::Cli::default();
        let (_node, url) = database(&docker).await?;
        let f = Fixture::load(&url).await?;

        // The fixture is what its doc says, or agreeing proves little: what
        // `caller` refers to (the ephemeral reference to `kept` only on the
        // chain), and a relation row belonging to `helper` alone.
        let named = |eph: &EphContext, seed: Vec<i64>, test: RefTest| {
            let query = build_children_query(
                &InstanceSet::Ids(iids(&seed)),
                test,
                &EphVisibility::combined(eph),
            );
            async {
                let rows: Family = f.rows(query).await;
                set(rows.iter().map(|(_, sym, ..)| sym.id))
            }
        };
        let holds = RefTest::relation(Rel::Holds);
        assert_eq!(
            named(&f.chained, vec![610], RefTest::EVERY).await,
            set([3, 4, 6, 10])
        );
        assert_eq!(
            named(&f.roots, vec![610], RefTest::EVERY).await,
            set([3, 4, 6])
        );
        assert_eq!(named(&f.chained, vec![610], holds).await, set([]));
        assert_eq!(named(&f.chained, vec![620], holds).await, set([4]));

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
            compared += edges_and_pages_agree(&f, eph, &all, &symbol_of, context).await;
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

        // The family read: (declaration, reference, symbol named).
        let family: Family = f.rows(build_children_query(&seed_set, test, &vis)).await;
        let rows: BTreeSet<(i64, i64, i64)> = family
            .iter()
            .map(|(_, sym, pd, sr, _)| (pd.id, sr.id, sym.id))
            .collect();
        let named = set(rows.iter().map(|r| r.2));

        // The walk from a parent.
        let role: Vec<i64> = f
            .rows(with::<BigInt>(
                vec![Relation::new("role", role_body(&seed_set, test, &vis))],
                "SELECT symbol FROM role",
            ))
            .await;
        assert_eq!(set(role), named, "role, {at}");
        compared += 1;

        // A compiled core's extent walk: the role's references, each with the
        // instance of the seed it sits in.
        let paired: Vec<(i64, i64)> = f
            .rows(with::<(BigInt, BigInt)>(
                vec![Relation::new(
                    "walk",
                    walk_referred_pairs(&seed_set, test, false, false, &vis),
                )],
                "SELECT near, symbol FROM walk",
            ))
            .await;
        assert_eq!(
            paired.into_iter().collect::<BTreeSet<_>>(),
            rows.iter().map(|r| (r.0, r.2)).collect::<BTreeSet<_>>(),
            "paired extent walk, {at}"
        );
        compared += 1;

        // The scope of a children read (`+ 0`), against the family read
        // filtered here.
        for scope in [vec![41], vec![-41], vec![30, 70], vec![40, 41, -41], vec![]] {
            let scope_symbols = set(scope.iter().filter_map(|i| symbol_of.get(i).copied()));
            let scoped: Family = f
                .rows(
                    build_children_query(&seed_set, test, &vis)
                        .filter(children_in_scope(&InstanceSet::Ids(iids(&scope)), &vis)),
                )
                .await;
            let scoped: BTreeSet<(i64, i64, i64)> = scoped
                .iter()
                .map(|(_, sym, pd, sr, _)| (pd.id, sr.id, sym.id))
                .collect();
            let expected: BTreeSet<(i64, i64, i64)> = rows
                .iter()
                .copied()
                .filter(|r| scope_symbols.contains(&r.2))
                .collect();
            assert_eq!(scoped, expected, "children in scope {scope:?}, {at}");
            compared += 1;
        }

        // The lateral test, against every candidate and against a few.
        for candidates in [all.to_vec(), vec![40, 41, 30, 70, 110, 120]] {
            let cands = extents("cands", &InstanceSet::Ids(iids(&candidates)), &vis);
            let ext = extents("ext", &seed_set, &vis);
            let hit = Relation::new("hit", lateral_test(cands.name(), ext.name(), test, &vis));
            let tested: Vec<i64> = f
                .rows(with::<BigInt>(
                    vec![cands, ext, hit],
                    "SELECT symbol FROM hit",
                ))
                .await;
            let candidate_symbols =
                set(candidates.iter().filter_map(|i| symbol_of.get(i).copied()));
            let expected: BTreeSet<i64> = named.intersection(&candidate_symbols).copied().collect();
            assert_eq!(set(tested), expected, "lateral test, {at}");
            compared += 1;
        }

        // The ask, read from the parents, against every child and a few.
        for children in [all.to_vec(), vec![40, 70, 31, -41]] {
            let child_symbols = set(children.iter().filter_map(|i| symbol_of.get(i).copied()));
            for want in [AskSide::Parents, AskSide::Children] {
                let relations = vec![
                    extents("ask_parents", &seed_set, &vis),
                    extents("ask_children", &InstanceSet::Ids(iids(&children)), &vis),
                    Relation::new("ask_inside", ask_inside(test, &vis)),
                ];
                let asked: Vec<i64> = f
                    .rows(with::<BigInt>(relations, &ask_answer(want, "")))
                    .await;
                let expected: BTreeSet<i64> = match want {
                    AskSide::Parents => rows
                        .iter()
                        .filter(|r| child_symbols.contains(&r.2))
                        .map(|r| r.0)
                        .collect(),
                    AskSide::Children => children
                        .iter()
                        .copied()
                        .filter(|y| symbol_of.get(y).is_some_and(|s| named.contains(s)))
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
                        .filter(refs_children_of_expr(&seed_set, &vis))
                        .select(symbol_instances::id),
                )
                .await;
            let expected = set(all
                .iter()
                .copied()
                .filter(|i| symbol_of.get(i).is_some_and(|s| named.contains(s))));
            assert_eq!(set(scoped), expected, "scope pre-filter, {at}");
            compared += 1;
        }
        compared
    }

    /// The edges among a set of instances, and the fetch-more reads of one
    /// symbol, against the family read of the same instances.
    async fn edges_and_pages_agree(
        f: &Fixture,
        eph: &EphContext,
        all: &[i64],
        symbol_of: &BTreeMap<i64, i64>,
        context: &str,
    ) -> usize {
        let family = |ids: Vec<i64>| {
            let query = build_children_query(
                &InstanceSet::Ids(iids(&ids)),
                RefTest::EVERY,
                &EphVisibility::combined(eph),
            );
            async move {
                let rows: Family = f.rows(query).await;
                rows
            }
        };
        let mut compared = 0;

        // The edges: each reference inside one of the instances to a symbol
        // with another instance among them, drawn to the lowest such id.
        for ids in [
            all.to_vec(),
            vec![610, 40, 41, -41, 620, -620, 30, 31, 70],
            vec![600, 610, 61],
        ] {
            let ids: Vec<i64> = ids
                .into_iter()
                .filter(|i| symbol_of.contains_key(i))
                .collect();
            let (edges, _) = f.index.find_edges_between(&iids(&ids), eph).await.unwrap();
            let found: BTreeSet<(i64, i64, i64)> = edges
                .iter()
                .map(|e| (e.from_instance_id, e.ref_id, e.to_instance_id))
                .collect();
            let expected: BTreeSet<(i64, i64, i64)> = family(ids.clone())
                .await
                .iter()
                .filter_map(|(_, sym, pd, sr, _)| {
                    let to = ids
                        .iter()
                        .copied()
                        .filter(|t| *t != pd.id && symbol_of.get(t) == Some(&sym.id))
                        .min()?;
                    Some((pd.id, sr.id, to))
                })
                .collect();
            assert_eq!(found, expected, "edges among {ids:?}, {context}");
            compared += 1;
        }

        // Fetch-more: one row per occurrence (a place in the text, per
        // instance of the symbol), its capped count, and the occurrences of
        // one edge.
        for symbol in [61, 62, 51, 50, 2, 5, 9] {
            let instances: Vec<i64> = symbol_of
                .iter()
                .filter(|(_, s)| **s == symbol)
                .map(|(i, _)| *i)
                .collect();
            let rows = family(instances).await;
            let (page, more) = f
                .index
                .find_symbol_references(symbol, None, 1000, eph)
                .await
                .unwrap();
            assert!(!more, "one page holds them all, {symbol}, {context}");
            let found: BTreeSet<(i64, i64, (i32, i32))> = page
                .iter()
                .map(|r| (r.from_instance_id, r.to_symbol, range(&r.from_offset_range)))
                .collect();
            assert_eq!(found.len(), page.len(), "one row per occurrence, {symbol}");
            let expected: BTreeSet<(i64, i64, (i32, i32))> = rows
                .iter()
                .map(|(_, sym, pd, sr, _)| (pd.id, sym.id, range(&sr.from_offset_range)))
                .collect();
            assert_eq!(found, expected, "references page of {symbol}, {context}");
            let (count, capped) = f
                .index
                .count_symbol_references(symbol, 1000, eph)
                .await
                .unwrap();
            assert_eq!(
                (count, capped),
                (page.len(), false),
                "count of {symbol}, {context}"
            );
            compared += 2;

            for to in set(rows.iter().map(|(_, sym, ..)| sym.id)) {
                let (occurrences, more) = f
                    .index
                    .find_edge_occurrences(symbol, to, None, 1000, eph)
                    .await
                    .unwrap();
                assert!(!more);
                let found: BTreeSet<(i32, (i32, i32))> = occurrences
                    .iter()
                    .map(|o| (o.from_object, range(&o.from_offset_range)))
                    .collect();
                assert_eq!(found.len(), occurrences.len(), "one row per place");
                let expected: BTreeSet<(i32, (i32, i32))> = rows
                    .iter()
                    .filter(|(_, sym, ..)| sym.id == to)
                    .map(|(_, _, _, sr, _)| (sr.from_object, range(&sr.from_offset_range)))
                    .collect();
                assert_eq!(found, expected, "occurrences {symbol} -> {to}, {context}");
                compared += 1;
            }
        }
        compared
    }

    /// The edge read before it chose a side (unit UE2), kept here as the
    /// reference the sides are compared with: every reference inside every
    /// candidate's extent, joined to the targets, under one `DISTINCT ON`
    /// and the per-source cap.
    struct EdgesFromExtents {
        layers: Vec<EphSqlFragment<diesel::sql_types::Bool>>,
        edge_limit: Option<i64>,
    }

    impl EdgesFromExtents {
        fn relations(ids: &[i64], vis: &EphVisibility, edge_limit: Option<i64>) -> With<Self> {
            let relations = vec![
                Relation::new("candidates", find_edges_candidates(iids(ids), vis)),
                Relation::new("targets", EdgeTargets),
            ];
            let reference = vis.pred("sr.layer");
            let instances = [
                vis.step_member("from_inst.layer"),
                vis.step_member("to_inst.layer"),
            ];
            let layers = std::iter::once(reference)
                .chain(instances.into_iter().flatten())
                .collect();
            With::new(relations, Self { layers, edge_limit })
        }
    }

    impl QueryId for EdgesFromExtents {
        type QueryId = ();
        const HAS_STATIC_QUERY_ID: bool = false;
    }

    impl Query for EdgesFromExtents {
        type SqlType = FindEdgesRowSqlType;
    }

    impl QueryFragment<Pg> for EdgesFromExtents {
        fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Pg>) -> diesel::QueryResult<()> {
            if self.edge_limit.is_some() {
                out.push_sql(
                    "SELECT ref_id, to_symbol, from_object, from_offset_range, \
                            to_instance_id, from_instance_id, sr_layer, from_layer, to_layer, \
                            roles, relation \
                     FROM ( SELECT de.*, \
                              row_number() OVER (PARTITION BY de.from_instance_id \
                                                 ORDER BY de.ref_id) AS edge_rn \
                            FROM ( ",
                );
            }
            out.push_sql(
                "SELECT DISTINCT ON (from_inst.id, sr.id) \
                      sr.id AS ref_id, sr.to_symbol, sr.from_object, sr.from_offset_range, \
                      to_inst.id AS to_instance_id, \
                      from_inst.id AS from_instance_id, \
                      sr.layer AS sr_layer, \
                      from_inst.layer AS from_layer, \
                      to_inst.layer AS to_layer, \
                      sr.roles, sr.relation \
                  FROM candidates from_inst \
                  JOIN index.symbol_refs sr \
                      ON ",
            );
            out.push_sql(&sits_in("sr", "from_inst"));
            out.push_sql(
                " \
                  JOIN targets to_inst \
                      ON to_inst.symbol = sr.to_symbol \
                  WHERE from_inst.id != to_inst.id",
            );
            for layer in &self.layers {
                out.push_sql(" AND ");
                layer.walk_ast(out.reborrow())?;
            }
            out.push_sql(" ORDER BY from_inst.id, sr.id, to_inst.id");
            if let Some(ref limit) = self.edge_limit {
                out.push_sql(") de ) ranked WHERE ranked.edge_rn <= ");
                out.push_bind_param::<diesel::sql_types::BigInt, _>(limit)?;
                out.push_sql(" ORDER BY ranked.from_instance_id, ranked.ref_id");
            }
            Ok(())
        }
    }

    /// An edge row, every column, in the order the read returns it.
    type EdgeRow = (i64, i64, i32, (i32, i32), i64, i64, i64, i64, i64, i16, i16);

    fn edge_rows(rows: Vec<crate::db_diesel::ImplicitEdge>) -> Vec<EdgeRow> {
        rows.iter()
            .map(|e| {
                (
                    e.ref_id,
                    e.to_symbol,
                    e.from_object,
                    range(&e.from_offset_range),
                    e.to_instance_id,
                    e.from_instance_id,
                    e.sr_layer,
                    e.from_layer,
                    e.to_layer,
                    e.roles,
                    e.relation,
                )
            })
            .collect()
    }

    /// The rows this test adds to its own database: a place of the
    /// directory `/` (symbol 50) over the second file, so one container has
    /// places in two files, as a module does.  `plain` (symbol 4) has more
    /// references than the candidates of most seeds have objects.
    fn container_over_two_files() -> String {
        format!(
            "SET search_path TO index, public;
             INSERT INTO symbol_instances
                 (id, symbol, object_id, offset_range, content_range, instance_type, layer, nesting_level, dfs_enter, dfs_exit)
             VALUES (501, 50, 2, int4range(0, 2000), int4range(0, 2000), {containment}, {root}, 0, 1000, 30000);",
            containment = crate::symbols::InstanceType::Containment as i32,
            root = super::super::agreement::ROOT_LAYER,
        )
    }

    /// UE2: THE EDGE READ GIVES THE ROWS IT GAVE BEFORE IT CHOSE A SIDE.
    /// Each side forced (the extents; every target symbol by `to_symbol`;
    /// every one by a probe per object) and the side the counts decide give,
    /// row for row and in order, the rows of the read from the extents
    /// ([`EdgesFromExtents`]), under every instantiation of the partition
    /// (Combined, the persistent half, each arm of the ephemeral half),
    /// without the per-source cap and with it.  The seeds include a
    /// container with places in two files and seeds whose candidates sit
    /// in one object, where `plain` has more references than there are
    /// objects; the counts are seen to take each side.
    #[tokio::test(flavor = "current_thread")]
    async fn each_side_of_the_edge_read_gives_the_rows_of_the_read_from_the_extents(
    ) -> anyhow::Result<()> {
        use diesel::connection::SimpleConnection;
        use diesel::sql_types::Bool;
        use diesel::Connection;

        let docker = testcontainers::clients::Cli::default();
        let (_node, url) = database(&docker).await?;
        let f = Fixture::load(&url).await?;
        diesel::pg::PgConnection::establish(&url)?.batch_execute(&container_over_two_files())?;

        let sides = [
            ("decided", EdgeSide::DECIDED),
            ("extents", EdgeSide::EXTENTS),
            ("light", EdgeSide::LIGHT),
            ("heavy", EdgeSide::HEAVY),
        ];
        let mut compared = 0;
        // What the decided read chose: (extents, heavy symbols, light symbols).
        let mut decided = BTreeSet::new();
        for (context, eph) in f.contexts() {
            let instances = f.instances(eph).await;
            let all: Vec<i64> = instances.iter().map(|(id, _)| *id).collect();
            let seeds = [
                all.clone(),
                vec![610, 41],
                vec![610, 41, 40, -41, 620, -620, 31, 30],
                vec![500, 501, 41, 40, 31, 30, 610],
                vec![501, 4, 600, 610],
                vec![600, 610, 620, 70],
                vec![-620, -41, 610],
            ];
            for seed in seeds {
                let seed: Vec<i64> = seed.into_iter().filter(|i| all.contains(i)).collect();
                // Each instantiation, as a fresh token per read (a token
                // counts the members it renders).
                let fresh = |half: &str| match half {
                    "combined" => EphVisibility::combined(eph),
                    "persistent" => EphVisibility::root_only(eph),
                    arm => EphVisibility::arm(eph, arm[4..].parse().unwrap()),
                };
                for half in ["combined", "persistent", "arm 0", "arm 1", "arm 2"] {
                    for edge_limit in [None, Some(1i64), Some(2), Some(3)] {
                        let at = format!("{context}, {half}, cap {edge_limit:?}, {seed:?}");
                        let reference = edge_rows(
                            f.rows(EdgesFromExtents::relations(&seed, &fresh(half), edge_limit))
                                .await,
                        );
                        for (name, side) in sides {
                            let vis = fresh(half);
                            let rows = edge_rows(
                                f.rows(With::new(
                                    edges_relations(iids(&seed), &vis, side),
                                    EdgesBetween::new(edge_limit),
                                ))
                                .await,
                            );
                            assert_eq!(rows, reference, "side {name}, {at}");
                            assert_eq!(vis.members(), 3, "three members, {at}");
                            compared += 1;
                        }
                    }
                    let vis = fresh(half);
                    let chose: Vec<(bool, i64, i64)> = f
                        .rows(with::<(Bool, BigInt, BigInt)>(
                            edges_relations(iids(&seed), &vis, EdgeSide::DECIDED),
                            "SELECT (SELECT extent FROM side), \
                                    (SELECT count(*) FROM tcount t WHERE t.k > (SELECT n FROM nobj)), \
                                    (SELECT count(*) FROM tcount t WHERE t.k <= (SELECT n FROM nobj))",
                        ))
                        .await;
                    let (extent, heavy, light) = chose[0];
                    decided.insert((extent, heavy > 0, light > 0));
                }
            }
        }
        assert!(compared > 500, "the test compared too little: {compared}");
        // The counts took each side, and the symbols side met both kinds.
        assert!(
            decided.iter().any(|(extent, ..)| *extent),
            "the extents were read: {decided:?}"
        );
        assert!(
            decided.iter().any(|(extent, heavy, _)| !*extent && *heavy),
            "a heavy symbol was probed per object: {decided:?}"
        );
        assert!(
            decided.iter().any(|(extent, _, light)| !*extent && *light),
            "a light symbol was read by `to_symbol`: {decided:?}"
        );
        Ok(())
    }
}
