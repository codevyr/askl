//! Derive reads: a statement's instances read from its neighbour's, as
//! the children of given parents or the parents of given children.
//!
//! A STATEMENT STANDS FOR INSTANCES, OR, WHEN IT SAYS `symbol`, FOR SYMBOLS
//! (`DECISIONS.md` §4h, law M), in a derive as in a compiled core
//! (`compiled.rs`): a containment row reaches the HELD INSTANCE, a reference
//! row the NAMED SYMBOL (every instance of it), and a container is one
//! thing by nature.  A derive KEEPS the rows that witness its line (the
//! oracle's point 7, units W2 and M2):
//!
//! - the children of given parents: the given rows are their things, a
//!   container row standing for every place of its container, a row of a
//!   statement that says `symbol` for every instance of its symbol
//!   ([`drivers`], read through its symbol when the derive reads, W1's
//!   point 4: not kept, not counted against the row budget).  A child keeps
//!   the instances those hold and every row of a symbol they refer to
//!   ([`ChildKeeps::Witnesses`]); a child that says `symbol` and has braces
//!   every row of each symbol it matched, so that the lines below it start
//!   from every instance of them ([`ChildKeeps::Symbols`],
//!   [`has_children_derive`]; the references name symbols already).  Only a
//!   marked statement reads a symbol's other instances;
//! - the parents of given children: the rows that hold an instance of the
//!   children's THINGS (the row itself, every place of a container, every
//!   instance of the symbol of a child that says `symbol`), or enclose a
//!   reference to the children's symbols: the rows whose own interval
//!   witnesses the line, of a container the places that do, never every
//!   place ([`has_parents_derive`]; the references name symbols already,
//!   and the read keeps the rows around them).
//!
//! A NOTICE'S DERIVE IS READ FROM THE ROWS AS GIVEN (unit F2,
//! [`Drivers::Given`]): a kept place of a container is that place, not every
//! place, and a kept instance of a marked statement that instance.  What it
//! finds is true of the thing, so a lower bound, and the read says it is
//! not whole where a given row's thing has a place not given (a marked
//! driver is one more thing kept in part, unit M2); the notice then says
//! "at least".  The statement's own derives take the given rows as things
//! ([`Drivers::Things`]).
//!
//! A CUT DERIVE IS A LOWER BOUND.  Every step reads true rows: a place of a
//! given thing is one of its places (a place of its container, an instance
//! of its marked symbol), a held instance is held and a referred symbol
//! referred to by a place of a given thing, an instance of a child's thing
//! is one, a container found holds it.  A step bounded at its budget (the
//! places of the given things, the walk, the instances of the children's
//! things, the containers found, the rows) only leaves rows out, and says
//! so (the mark row), as does the cap ([`kept_to_cap`]); a row kept is
//! related to a given row's thing, so to a true row of the neighbour when
//! the neighbour is cut.
//!
//! A CUT SAYS WHAT IS MISSING (unit D1; [`Derived`], the [`CapOutcome`] the
//! lone read and the compiled core say it with).  What running past a
//! budget leaves out depends on the step:
//!
//! - a step BEFORE THE LAST, past its budget, leaves out part of what the
//!   last step starts from, so possibly symbols: the drivers (the places of
//!   a given container, the instances of a marked driver's symbol), the
//!   held step of a marked child with braces (it counts (place, held
//!   instance) pairs, not symbols), the references read of a child along
//!   references, the instances of the children's things of a parent along
//!   containment.  None can be settled without reading on past its budget:
//!   the read is CUT (the step's overflow row);
//! - the LAST STEP (the walk of an unmarked child; every row of each held
//!   symbol; the instances of each symbol referred to; the containers of
//!   each child instance; the declarations around a reference to the
//!   children's symbols) past the row budget, every step before it read
//!   whole: the rows it left out are rows of the same complete input, and
//!   ONE LOOK settles it ([`kept_to_cap`]'s `other`, the lone read's
//!   `sym_other`): the step read again for its first row of a symbol not
//!   kept.  None: NOT EVERY INSTANCE READ, every symbol it reaches is kept with a row.
//!   One: CUT.  The look stops at its first row.
//!
//! EVERY LOOK HAS A BUDGET (unit H1, [`Other`]).  Where an earlier step
//! bounds it, it is driven from that step: the held symbols not kept of a
//! marked child, each to its first row (bounded by `held`); the symbols
//! referred to and not kept, each to its first instance (bounded by
//! `referenced`); the containers of each given row, each row's read
//! stopped at its first (bounded by `child_instances`).  Where nothing does
//! (the walk of an unmarked child: the extents of up to the budget of
//! places; every reference to the children's symbols), the look reads
//! the step's rows to its own limit ([`SymbolCap::look`], twice the row
//! budget).  One that reads to that limit without finding a symbol not kept
//! has settled nothing: the derive is CUT, the coarse outcome, which is
//! always true.  The rows kept are the same either way.
//!
//! What is read from a derive with not every instance read is still a lower bound, as of a
//! cut one ([`Operand::Cut`]).

use super::*;

/// A LINE AS A DERIVE READS IT (unit PA2): its row test, and, for a line
/// decided on the pair (`calls and writes`, `refs and not calls`), the
/// expression and which of its pairs the derive keeps.  Such a line reads
/// the rows `edge` admits (the rows its pairs are made of), grouped by pair
/// (the thing of the parent row a reference sits in, and the symbol it
/// names) and kept where `pair` says ([`PairTest::having`]): THE GROUPED
/// READ, all in SQL.  An [`Edge`] is a line of one row test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeriveLine {
    pub edge: Edge,
    pub pair: Option<crate::db_diesel::pair_verdict::PairTest>,
}

impl From<Edge> for DeriveLine {
    fn from(edge: Edge) -> DeriveLine {
        DeriveLine { edge, pair: None }
    }
}

/// THE GROUPED READ OF A DERIVE (unit PA2): the steps that keep, of the
/// reference rows `rows` (a select of [`PAIR_ROWS`] read to `budget`), the
/// pairs `pair` keeps: `pair_rows`, the rows, bounded; then `pair_kept`,
/// their pairs `(parent_symbol, parent_thing, to_symbol)` grouped and kept
/// by the verdict ([`PairTest::having`]).  The thing of a parent row is 0
/// for a container's place and for every row of a statement that says
/// `symbol` (`by_symbol`), the row otherwise (`DECISIONS.md` §4h), the
/// instance types bound.  A pair is decided only on every row of it: the
/// caller reads through the pairs only when `pair_rows` was read whole
/// (its [`Relation::complete_sql`]), and is cut otherwise.
///
/// OVER TWO TABLES (unit TT1, [`PairTest::two_tables`]): the rows are those
/// of [`two_table_pair_rows`], reference rows and containment rows with
/// their column `contained`; each kept pair also says what it shows
/// (`shows`: its symbol, or the instances its parent holds,
/// [`PairTest::shows`]).
///
/// [`PairTest::having`]: crate::db_diesel::pair_verdict::PairTest::having
/// [`PairTest::two_tables`]: crate::db_diesel::pair_verdict::PairTest::two_tables
/// [`PairTest::shows`]: crate::db_diesel::pair_verdict::PairTest::shows
fn grouped_pairs(
    rows: impl diesel::query_builder::QueryFragment<Pg> + Send + 'static,
    budget: Option<i64>,
    by_symbol: bool,
    pair: &crate::db_diesel::pair_verdict::PairTest,
    listed: bool,
    gated: bool,
) -> GroupedPairs {
    let rows = Relation::new("pair_rows", rows);
    let rows = match budget {
        Some(budget) => rows.bounded(budget),
        None => rows,
    };
    // THE GATE (one form for every arm): whether `pair_rows` was read whole,
    // a one-row step of its own, read by `pair_kept` alone.  No other step
    // tests the count: a scalar count inside a large join is what the
    // planner spent 150 ms on (unit TT1, measured on dev).
    let whole = match (budget, gated) {
        (Some(budget), true) => Some(Relation::new(
            PAIR_WHOLE,
            relation::Spliced::new().sql(format!(
                "SELECT count(*) <= {budget} AS whole FROM (SELECT 1 FROM pair_rows LIMIT {}) r",
                budget + 1
            )),
        )),
        _ => None,
    };
    let gate = whole
        .as_ref()
        .map(|_| format!(" AND (SELECT w.whole FROM {PAIR_WHOLE} w)"))
        .unwrap_or_default();
    let (mut contained, mut shows) = if pair.two_tables() {
        (
            ", g.contained AS contained".to_string(),
            format!(", {} AS shows", pair.shows("p")),
        )
    } else {
        (String::new(), String::new())
    };
    // The rows of a listing say which of them it lists
    // ([`listing_pair_rows`]): a pair is shown where one of them is.
    if listed {
        contained.push_str(", g.listed AS listed");
        shows.push_str(", bool_or(p.listed) AS listed");
    }
    let kept = Relation::new(
        "pair_kept",
        EphSqlFragment::<diesel::sql_types::BigInt>::builder()
            .sql(format!(
                "SELECT p.parent_symbol AS parent_symbol, p.parent_thing AS parent_thing, \
                  p.to_symbol AS to_symbol{shows} FROM (SELECT g.parent_symbol AS parent_symbol, ",
            ))
            .thing_in("g", by_symbol)
            .sql(format!(
                " AS parent_thing, g.to_symbol AS to_symbol, g.roles AS roles, \
                 g.relation AS relation{contained} FROM pair_rows g) p \
                 GROUP BY p.parent_symbol, p.parent_thing, p.to_symbol HAVING {}{gate}",
                pair.having("p")
            ))
            .build(),
    );
    GroupedPairs { rows, whole, kept }
}

/// The name of the gate of [`grouped_pairs`].
const PAIR_WHOLE: &str = "pair_whole";

/// THE STEPS OF A GROUPED READ ([`grouped_pairs`]): the rows of the pairs,
/// bounded; the gate that says they were read whole (when the pairs kept
/// depend on it); the pairs kept.  Later steps read `kept` only.
struct GroupedPairs {
    rows: Relation,
    whole: Option<Relation>,
    kept: Relation,
}

impl GroupedPairs {
    /// The steps, in the order they are written.
    fn steps(self) -> Vec<Relation> {
        let mut steps = vec![self.rows];
        steps.extend(self.whole);
        steps.push(self.kept);
        steps
    }
}

/// THE LINES BETWEEN TWO WHOLE SETS (units PA2, TT1; the placement law): the
/// places `places` (a step with `id`: the places of the parent's things)
/// and the child's whole rows `within`, by their symbols: the references to
/// those symbols that sit in the places, and (`two`) the instances of them
/// the places hold.  Every line of every pair between them, read BY TARGET
/// and restricted to the places, never as all the places refer to.  Two
/// ways read the references; which is a matter of cost, decided before the
/// read by a count ([`PAIR_SIDE`], a one-row step): one probe per (place,
/// target) by the reference's target and object (`symbol_refs_layer_uq`),
/// or every reference to the targets, then kept where it sits in a place.
/// The first when the second would read more rows than there are probes
/// (`kfree` under a few functions), the second otherwise (a module and a
/// handful of names).  The rows are those of [`listing_pair_rows`], every
/// one listed.  Returns the steps to write before them, and the rows.
fn pair_lines_between(
    places: &RelationName,
    within: &InstanceSet,
    test: RefTest,
    two: bool,
    vis: &EphVisibility,
) -> (Vec<Relation>, relation::Spliced) {
    let targets = Relation::new(
        PAIR_TARGETS,
        EphSqlFragment::<diesel::sql_types::BigInt>::builder()
            .sql("SELECT DISTINCT w.symbol AS symbol FROM index.symbol_instances w WHERE ")
            .in_set("w.id", within)
            .sql(" AND ")
            .eph_visibility("w.layer", vis)
            .build(),
    );
    let at = EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(format!(
            "SELECT pd.id AS id, pd.object_id AS object_id, pd.dfs_enter AS dfs_enter, \
             pd.dfs_exit AS dfs_exit, pd.nesting_level AS nesting_level, \
             pd.instance_type AS instance_type, pd.symbol AS symbol \
             FROM {places} d JOIN index.symbol_instances pd ON pd.id = d.id WHERE "
        ))
        .eph_visibility("pd.layer", vis)
        .build();
    let at = Relation::new(PAIR_PLACES, at);
    let side = Relation::new(
        PAIR_SIDE,
        EphSqlFragment::<diesel::sql_types::BigInt>::builder()
            .sql(format!(
                "SELECT count(*) > n.probes AS probe FROM (SELECT (SELECT count(*) FROM {PAIR_PLACES}) \
                 * (SELECT count(*) FROM {PAIR_TARGETS}) AS probes) n, LATERAL (SELECT 1 FROM \
                 {PAIR_TARGETS} t JOIN index.symbol_refs sr ON sr.to_symbol = t.symbol WHERE "
            ))
            .eph_visibility("sr.layer", vis)
            .sql(format!(
                "{} LIMIT n.probes + 1) x GROUP BY n.probes",
                crate::db_diesel::reference_test::and_passes("sr", test)
            ))
            .build(),
    );
    let columns = "pd.id AS id, pd.instance_type AS instance_type, pd.symbol AS parent_symbol, \
                   sr.to_symbol AS to_symbol, sr.roles AS roles, sr.relation AS relation, \
                   FALSE AS contained, TRUE AS listed, NULL::bigint AS held";
    let refs_tail = |b: EphSqlBuilderBool| {
        b.eph_visibility("sr.layer", vis)
            .sql(crate::db_diesel::reference_test::and_passes("sr", test))
    };
    // One probe per (place, target).
    let probes = refs_tail(
        EphSqlFragment::<diesel::sql_types::Bool>::builder().sql(format!(
            "SELECT {columns} FROM {PAIR_TARGETS} t CROSS JOIN {PAIR_PLACES} pd \
             CROSS JOIN LATERAL (SELECT sr.* FROM index.symbol_refs sr WHERE \
             sr.to_symbol = t.symbol AND {} AND ",
            fragments::sits_in("sr", "pd")
        )),
    )
    .sql(format!(
        " OFFSET 0) sr WHERE (SELECT s.probe FROM {PAIR_SIDE} s)"
    ))
    .build();
    // Every reference to the targets, kept where it sits in a place.
    let by_target = refs_tail(
        EphSqlFragment::<diesel::sql_types::Bool>::builder().sql(format!(
            "SELECT {columns} FROM {PAIR_TARGETS} t CROSS JOIN LATERAL (SELECT sr.* FROM \
             index.symbol_refs sr WHERE sr.to_symbol = t.symbol AND "
        )),
    )
    .sql(format!(
        " OFFSET 0) sr JOIN {PAIR_PLACES} pd ON {} WHERE NOT (SELECT s.probe FROM {PAIR_SIDE} s)",
        fragments::sits_in("sr", "pd")
    ))
    .build();
    let mut rows = relation::Spliced::new()
        .sql("(")
        .part(probes)
        .sql(") UNION ALL (")
        .part(by_target)
        .sql(")");
    if two {
        let held = EphSqlFragment::<diesel::sql_types::Bool>::builder()
            .sql(format!(
                "SELECT pd.id AS id, pd.instance_type AS instance_type, pd.symbol AS parent_symbol, \
                 o.symbol AS to_symbol, NULL::int2 AS roles, NULL::int2 AS relation, TRUE AS \
                 contained, TRUE AS listed, o.id AS held FROM {PAIR_TARGETS} t JOIN \
                 index.symbol_instances o ON o.symbol = t.symbol JOIN {PAIR_PLACES} pd ON \
                 pd.object_id = o.object_id AND {} WHERE ",
                fragments::contains("pd", "o")
            ))
            .eph_visibility("o.layer", vis)
            .build();
        rows = rows.sql(" UNION ALL (").part(held).sql(")");
    }
    (vec![targets, at, side], rows)
}

/// The steps of [`pair_lines_between`].
const PAIR_TARGETS: &str = "pair_targets";
const PAIR_PLACES: &str = "pair_places";
const PAIR_SIDE: &str = "pair_side";

/// A boolean fragment in the making.
type EphSqlBuilderBool = crate::db_diesel::mixins::EphSqlBuilder<diesel::sql_types::Bool>;

/// THE ROWS OF THE PAIRS OF A LISTING (units PA2, TT1): every line from the
/// places of the given things (`drivers`) to a symbol the statement admits,
/// as the rows of [`grouped_pairs`]: the references `test` admits that sit
/// in them ([`PAIR_ROWS`], `contained` false), and, over two tables
/// (`two`), the instances they hold (`roles` and `relation` NULL,
/// `contained` true).  A pair is judged on ALL its lines (`DECISIONS.md`
/// "The pair test": one parent thing and one target symbol over all the
/// lines between them), so these are read under the statement's own words
/// and its scope (`within`, of the symbol named) only; the listing's
/// traversal (`nested`, folded symbols, the outer-parent bound) chooses
/// what is SHOWN, never what a pair is: the rows it admits are read again,
/// marked `listed`, and a kept pair is shown where one of its rows is
/// listed.  A traversal that admits every row is not read twice: every row
/// is listed.
fn listing_pair_rows(
    drivers: &RelationName,
    test: RefTest,
    traversal: &ChildTraversal,
    filter: &NodePredicate,
    within: Option<&InstanceSet>,
    two: bool,
    vis: &EphVisibility,
) -> Result<(Vec<Relation>, relation::Spliced)> {
    // The child whole and the listing reading no level: the lines between
    // the two sets, by the child's symbols ([`pair_lines_between`]).
    if let Some(within) = within.filter(|_| *traversal == ChildTraversal::default()) {
        return Ok(pair_lines_between(drivers, within, test, two, vis));
    }
    let places = InstanceSet::Of(drivers.clone());
    // What the pairs are judged on: the listing's traversal, or, where it
    // reads a level (`nested`), the same without it, and the rows it lists
    // read again, marked.
    let facts = traversal.pair_facts();
    let twice = facts.is_some();
    let facts = facts.as_ref().unwrap_or(traversal);
    let references = |traversal: &ChildTraversal| -> Result<_> {
        let mut references = build_children_query(&places, test, vis);
        if let Some(expr) = traversal.compose_children(vis)? {
            references = references.filter(expr);
        }
        if let Some(expr) = filter.compose_derive_child(vis) {
            references = references.filter(expr);
        }
        // A WHOLE CHILD IS READ BY ITS SYMBOLS (the placement law): its
        // symbols are the index condition the read starts from (by target
        // and object), never a filter on everything the places refer to.
        if let Some(within) = within {
            references = references.filter(
                EphSqlFragment::<diesel::sql_types::Bool>::builder()
                    .targets_symbols_of(
                        "symbol_refs",
                        "si2",
                        within.into(),
                        vis,
                        fragments::Hint::Index,
                    )
                    .build(),
            );
        }
        Ok(references)
    };
    let held = |traversal: &ChildTraversal| {
        let mut held = build_has_children_query(&places, vis);
        if let Some(expr) = traversal.traversal().compose_has_children(vis) {
            held = held.filter(expr);
        }
        if let Some(expr) = filter.compose_derive_has_children(vis) {
            held = held.filter(expr);
        }
        if let Some(within) = within {
            held = held.filter(
                EphSqlFragment::<diesel::sql_types::Bool>::builder()
                    .sql("contained_instances.symbol IN (SELECT w.symbol FROM index.symbol_instances w WHERE ")
                    .in_set("w.id", within)
                    .sql(")")
                    .build(),
            );
        }
        held
    };
    let reference_rows = |listed: bool| {
        format!("{PAIR_ROWS}, FALSE AS contained, {listed} AS listed, NULL::bigint AS held")
    };
    let held_rows = |listed: bool| {
        format!(
            "symbol_instances.id AS id, symbol_instances.instance_type AS instance_type, \
             symbol_instances.symbol AS parent_symbol, contained_instances.symbol AS to_symbol, \
             NULL::int2 AS roles, NULL::int2 AS relation, TRUE AS contained, {listed} AS listed, \
             contained_instances.id AS held"
        )
    };
    let mut out =
        relation::Spliced::new()
            .sql("(")
            .part(
                references(facts)?
                    .select(diesel::dsl::sql::<ListingRowsSql>(&reference_rows(!twice))),
            );
    if two {
        out = out
            .sql(") UNION ALL (")
            .part(held(facts).select(diesel::dsl::sql::<ListingRowsSql>(&held_rows(!twice))));
    }
    if twice {
        out = out
            .sql(") UNION ALL (")
            .part(
                references(traversal)?
                    .select(diesel::dsl::sql::<ListingRowsSql>(&reference_rows(true))),
            );
        if two {
            out = out
                .sql(") UNION ALL (")
                .part(held(traversal).select(diesel::dsl::sql::<ListingRowsSql>(&held_rows(true))));
        }
    }
    Ok((Vec::new(), out.sql(")")))
}

/// [`listing_pair_rows`]' types: [`CandidateRowsSql`], `contained`, `listed`
/// and the held instance of a containment row (`held`).
type ListingRowsSql = (
    diesel::sql_types::BigInt,
    diesel::sql_types::Integer,
    diesel::sql_types::BigInt,
    diesel::sql_types::BigInt,
    diesel::sql_types::Nullable<diesel::sql_types::SmallInt>,
    diesel::sql_types::Nullable<diesel::sql_types::SmallInt>,
    diesel::sql_types::Bool,
    diesel::sql_types::Bool,
    diesel::sql_types::Nullable<diesel::sql_types::BigInt>,
);

/// EVERY LINE OF EACH CANDIDATE PAIR (unit PA2), as the rows of
/// [`PAIR_ROWS`]: for each distinct (parent thing, symbol named) of the
/// `candidates` step (rows of [`PAIR_ROWS`]), the references `test` admits
/// from every place of the thing (the row itself; every place of a
/// container; every instance of a symbol of a statement that says `symbol`,
/// `by_symbol`) to that symbol.  Read from the parent's places, by the
/// reference's target and object (`symbol_refs_layer_uq`): a pair's lines all
/// start inside its parent, so a target with many references elsewhere costs
/// nothing here.
fn lines_of_candidates(
    candidates: &RelationName,
    by_symbol: bool,
    test: RefTest,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    lines_in_places(candidates, by_symbol, LinesOf::References(test, false), vis)
}

/// EVERY LINE OF EACH CANDIDATE PAIR OVER TWO TABLES (unit TT1): the rows
/// of [`lines_of_candidates`] with `contained` false, and, from the same
/// places, the visible instances of the pair's symbol each holds, with NULL
/// `roles` and `relation` and `contained` true: the rows
/// [`grouped_pairs`] judges a two-table pair on.
fn two_table_lines_of_candidates(
    candidates: &RelationName,
    by_symbol: bool,
    test: RefTest,
    vis: &EphVisibility,
) -> relation::Spliced {
    relation::Spliced::new()
        .sql("(")
        .part(lines_in_places(
            candidates,
            by_symbol,
            LinesOf::References(test, true),
            vis,
        ))
        .sql(") UNION ALL (")
        .part(lines_in_places(
            candidates,
            by_symbol,
            LinesOf::Containment,
            vis,
        ))
        .sql(")")
}

/// Which table [`lines_in_places`] reads: the references a test admits
/// (with the column `contained`, false, when the rows are of two tables),
/// or containment.
#[derive(Clone, Copy)]
enum LinesOf {
    References(RefTest, bool),
    Containment,
}

/// The lines of each candidate pair from the places of its parent thing,
/// of one table ([`LinesOf`]).
fn lines_in_places(
    candidates: &RelationName,
    by_symbol: bool,
    table: LinesOf,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    let head = match table {
        LinesOf::References(_, false) => {
            "SELECT pd.id AS id, pd.instance_type AS instance_type, pd.symbol AS parent_symbol, \
              sr.to_symbol AS to_symbol, sr.roles AS roles, sr.relation AS relation \
              FROM (SELECT DISTINCT c.parent_symbol AS symbol, "
        }
        LinesOf::References(_, true) => {
            "SELECT pd.id AS id, pd.instance_type AS instance_type, pd.symbol AS parent_symbol, \
              sr.to_symbol AS to_symbol, sr.roles AS roles, sr.relation AS relation, \
              FALSE AS contained FROM (SELECT DISTINCT c.parent_symbol AS symbol, "
        }
        LinesOf::Containment => {
            "SELECT pd.id AS id, pd.instance_type AS instance_type, pd.symbol AS parent_symbol, \
              o.symbol AS to_symbol, NULL::int2 AS roles, NULL::int2 AS relation, \
              TRUE AS contained FROM (SELECT DISTINCT c.parent_symbol AS symbol, "
        }
    };
    let mut b = EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(head)
        .thing_in("c", by_symbol)
        .sql(format!(
            " AS thing, c.to_symbol AS to_symbol FROM {candidates} c) k CROSS JOIN LATERAL ("
        ));
    if by_symbol {
        b = b
            .sql("(SELECT pd.* FROM index.symbol_instances pd WHERE pd.symbol = k.symbol AND ")
            .eph_visibility("pd.layer", vis);
    } else {
        b = b
            .sql("(SELECT pd.* FROM index.symbol_instances pd WHERE k.thing <> 0 AND pd.id = k.thing AND ")
            .eph_visibility("pd.layer", vis)
            .sql(") UNION ALL (SELECT pd.* FROM index.symbol_instances pd WHERE k.thing = 0 \
                  AND pd.symbol = k.symbol AND ")
            .eph_visibility("pd.layer", vis)
            .sql(" AND pd.instance_type IN (")
            .instance_type(crate::symbols::InstanceType::Containment)
            .sql(", ")
            .instance_type(crate::symbols::InstanceType::Sentinel)
            .sql(")");
    }
    match table {
        LinesOf::References(test, _) => b
            .sql(format!(
                ")) pd JOIN index.symbol_refs sr ON {} AND sr.to_symbol = k.to_symbol WHERE ",
                fragments::sits_in("sr", "pd")
            ))
            .eph_visibility("sr.layer", vis)
            .sql(crate::db_diesel::reference_test::and_passes("sr", test))
            .build(),
        LinesOf::Containment => b
            .sql(format!(
                ")) pd JOIN index.symbol_instances o ON o.object_id = pd.object_id AND {} \
                 AND o.symbol = k.to_symbol WHERE ",
                fragments::contains("pd", "o")
            ))
            .eph_visibility("o.layer", vis)
            .build(),
    }
}

/// The select list of a derive's reference rows for [`grouped_pairs`]: the
/// parent row (`id`, `instance_type`: its thing), its symbol, the symbol
/// named and the reference's facts.
const PAIR_ROWS: &str = "parent_decls.id AS id, parent_decls.instance_type AS instance_type, \
     parent_decls.symbol AS parent_symbol, symbol_refs.to_symbol AS to_symbol, \
     symbol_refs.roles AS roles, symbol_refs.relation AS relation";

/// [`PAIR_ROWS`] and the four layers of a derived row: the candidates of a
/// parents derive decided on the pair, read again as its rows.
type CandidateRowsSql = (
    diesel::sql_types::BigInt,
    diesel::sql_types::Integer,
    diesel::sql_types::BigInt,
    diesel::sql_types::BigInt,
    diesel::sql_types::SmallInt,
    diesel::sql_types::SmallInt,
    diesel::sql_types::BigInt,
    diesel::sql_types::BigInt,
    diesel::sql_types::BigInt,
    diesel::sql_types::BigInt,
);

/// What a probe found for the statement being derived, as an
/// [`InstanceSet`], sorted and deduplicated: the binds are part of the
/// SQL-cache key, so the same set must render the same way.
fn canonical_instance_set(within: &Set<SymbolInstanceId, Whole>) -> InstanceSet {
    InstanceSet::Ids(canonical_ids(within.iter()))
}

/// The ids a derive reads from, sorted and deduplicated (the binds are part
/// of the SQL-cache key; callers pass selection-order ids).
///
/// A cut neighbour is derived from as it is: what it holds or refers to is
/// read for the rows it has, and the derive's own limit says whether the
/// result is all of what those rows lead to.
fn derive_sources(from: &Operand<SymbolInstanceId>) -> Vec<SymbolInstanceId> {
    let ids = match from {
        Operand::Whole(set) => set.ids(),
        Operand::Cut(set) => set.legacy_cut_ids(),
    };
    canonical_ids(ids.iter().copied())
}

/// A row of a derive kept to the read cap: the derived instance's symbol
/// and id, and the layers of the rows it was read through (what the leak
/// check reads).  The mark rows ([`kept_to_cap`]) have id 0: no instance
/// has it ([`relation::PROBE_OVERFLOW`]).  The cut mark is all zeros; the
/// mark of a read with not every instance read has [`NOT_EVERY_INSTANCE_READ`] for its symbol.
type DerivedRow = (i64, i64, i64, i64, i64, i64);

/// The symbol of the mark row that says a derive has NOT EVERY INSTANCE READ (unit
/// D1, [`kept_to_cap`]): every symbol found, its rows past the budget.
/// Negative, so never a symbol's id in the root layers, and with id 0 never
/// a row's.
const NOT_EVERY_INSTANCE_READ: i64 = -1;

/// The step of [`kept_to_cap`] that holds the symbols a derive kept.
const KEPT_SYMBOLS: &str = "derived_symbols";

/// SQL that holds when `column`, a symbol, is not one a derive kept: the
/// test of its look for one more symbol ([`kept_to_cap`]'s `other`).
fn not_kept(column: &str) -> String {
    format!("NOT ({column} IN (SELECT symbol FROM {KEPT_SYMBOLS}))")
}

/// The outer query of [`kept_to_cap`]: [`DerivedRow`]s.
pub(crate) struct KeptOut {
    sql: String,
}

impl diesel::query_builder::QueryId for KeptOut {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl diesel::query_builder::Query for KeptOut {
    type SqlType = (
        diesel::sql_types::BigInt,
        diesel::sql_types::BigInt,
        diesel::sql_types::BigInt,
        diesel::sql_types::BigInt,
        diesel::sql_types::BigInt,
        diesel::sql_types::BigInt,
    );
}

impl diesel::query_builder::QueryFragment<Pg> for KeptOut {
    fn walk_ast<'b>(
        &'b self,
        mut out: diesel::query_builder::AstPass<'_, 'b, Pg>,
    ) -> diesel::QueryResult<()> {
        out.push_sql(&self.sql);
        Ok(())
    }
}

/// The select list a derive's rows are read with ([`DerivedRow`]): the
/// derived side's symbol and instance (`symbol`, `id`), and four layers.
fn derived_columns(
    symbol: &str,
    id: &str,
    layers: [&str; 4],
) -> diesel::expression::SqlLiteral<(
    diesel::sql_types::BigInt,
    diesel::sql_types::BigInt,
    diesel::sql_types::BigInt,
    diesel::sql_types::BigInt,
    diesel::sql_types::BigInt,
    diesel::sql_types::BigInt,
)> {
    diesel::dsl::sql(&format!(
        "{symbol} AS symbol, {id} AS id, {} AS l1, {} AS l2, {} AS l3, {} AS l4",
        layers[0], layers[1], layers[2], layers[3]
    ))
}

/// THE ROWS A DERIVE KEEPS, TO THE READ CAP (unit U2, [`SymbolCap`]): of the
/// `rows` the derive reads (a select of [`derived_columns`], read to the
/// row budget, `cap.rows()`, by its caller's `LIMIT`), the rows of at most
/// `cap + 1` symbols, every such row, each instance once.  Three steps
/// after the read's own `relations`: the rows read (`derived`), the symbols
/// kept (`SELECT DISTINCT symbol … LIMIT cap+1`), and the outer query, the
/// rows of those symbols, with a mark row (all zeros) when the symbols ran
/// past the cap or the rows past the budget; a bounded relation of the
/// read's own that ran past its budget gives the same row
/// ([`With::or_overflow_row`]).  The same rule as a compiled core's
/// statements (`compiled::Steps::kept_to_cap`); no order.
///
/// A CUT SAYS WHAT IS MISSING (unit D1, after the lone read's
/// `symbols_read`).  The rows a derive counts its symbols over are read to
/// the row budget (`derived`, by the caller's `LIMIT`), so a derive past
/// that budget has not seen every row its last step reaches, and some of
/// them may be of a symbol it did not keep.  Two mark rows:
///
/// - the CUT mark (all zeros): more symbols than the cap; or the rows past
///   the budget and a row of a symbol not kept lies past it (`other`, the
///   caller's last step read again for the first row of a symbol not among
///   [`KEPT_SYMBOLS`], [`not_kept`], stopped at that row); a step before it
///   that ran past its budget gives the same row ([`With::or_overflow_row`]);
/// - the IN-PART mark ([`NOT_EVERY_INSTANCE_READ`]): the rows past the budget within the cap
///   in symbols.  Alone (no cut mark), every symbol the derive's last step
///   reaches is among those kept, each with a row kept: it is SHOWN IN
///   PART.
///
/// The look past the budget is paid only when it can decide: a `CASE`, in
/// order, so that it runs only when the symbols are within the cap, the
/// rows past the budget and every step before the last one read whole (a
/// step past its budget has already made the read cut; its `other` would
/// read through a part).  `AND` would leave the order to the planner (the
/// lone read: 29 ms of `g"*_init"` for nothing).  The step `other` is
/// computed only when the `CASE` reaches it (a `WITH` step is read as its
/// reader pulls).
fn kept_to_cap<R, Q>(
    relations: Vec<Relation>,
    rows: R,
    other: Other<Q>,
    cap: SymbolCap,
) -> With<KeptOut>
where
    R: diesel::query_builder::QueryFragment<Pg> + Send + 'static,
    Q: diesel::query_builder::QueryFragment<Pg> + Send + 'static,
{
    kept_to_cap_of(relations, rows, None, other, cap)
}

/// WHAT A DERIVE LOOKS AT PAST ITS ROW BUDGET (units D1, H1): the step
/// `derived_other` of [`kept_to_cap`].
enum Other<Q> {
    /// A look bounded by an earlier step of the read, read as it is: the
    /// first row of a symbol not kept, the test of not being kept
    /// ([`not_kept`]) inside it, so that it stops at that row; bounded by
    /// the step it is driven from (the held symbols not kept, each read to
    /// its first row; the symbols referred to and not kept, each read to its
    /// first instance; the containers of each given row, each row's read
    /// stopped at its first).
    Probe(Q),
    /// The last step's rows, with a `symbol` column, which nothing before
    /// them bounds (the walk of an unmarked child, the declarations around
    /// the references to the children's symbols): read to the look's limit
    /// ([`SymbolCap::look`], [`relation::Look`]).  Past it the look has
    /// settled nothing, and the read is cut.
    Rows(Q),
}

/// [`kept_to_cap`], where the rows ran past the budget when the step
/// `budget` did (a step read to the budget before a cover, [`covered`]),
/// or `derived` itself when `None`.
fn kept_to_cap_of<R, Q>(
    mut relations: Vec<Relation>,
    rows: R,
    budget: Option<&str>,
    other: Other<Q>,
    cap: SymbolCap,
) -> With<KeptOut>
where
    R: diesel::query_builder::QueryFragment<Pg> + Send + 'static,
    Q: diesel::query_builder::QueryFragment<Pg> + Send + 'static,
{
    let steps: Vec<String> = relations
        .iter()
        .filter_map(Relation::complete_sql)
        .collect();
    let steps = match steps.is_empty() {
        true => "true".to_string(),
        false => steps.join(" AND "),
    };
    let derived = Relation::new("derived", rows);
    // The symbols kept: counted over the rows to the budget, as without a
    // cover, and, through the cover's gate, the cover's (every symbol the
    // cover is of, fewer than the cap then): which symbols a read cut in
    // symbols keeps is what it was.
    let counted = match budget {
        Some(plain) => format!(
            "(SELECT DISTINCT d.symbol AS symbol FROM {plain} d LIMIT {}) \
             UNION (SELECT v.symbol FROM {COVER_SET} v WHERE (SELECT covers FROM {COVER_GATE}))",
            cap.symbols().get()
        ),
        None => format!(
            "SELECT DISTINCT d.symbol AS symbol FROM {} d LIMIT {}",
            derived.name(),
            cap.symbols().get()
        ),
    };
    let symbols = Relation::new(KEPT_SYMBOLS, relation::Spliced::new().sql(counted));
    let (other, look) = match other {
        Other::Probe(q) => {
            let other = Relation::new("derived_other", q);
            let found = format!("EXISTS (SELECT 1 FROM {})", other.name());
            (other, found)
        }
        Other::Rows(q) => {
            let limit = cap.look();
            let other = match limit {
                ReadLimit::UNLIMITED => Relation::new("derived_other", q),
                limit => Relation::new("derived_other", q).counted(limit.get() - 1),
            };
            let not = not_kept("o.symbol");
            let look = relation::Look {
                look: &other.name().to_string(),
                not_kept: &not,
                limit: limit.get(),
            }
            .cuts();
            (other, look)
        }
    };
    let past_cap = format!(
        "(SELECT count(*) FROM {}) >= {}",
        symbols.name(),
        cap.symbols().get()
    );
    let within_budget = format!(
        "(SELECT count(*) FROM {}) < {}",
        budget.map_or_else(|| derived.name().to_string(), str::to_string),
        cap.rows().get()
    );
    // The rows kept (unit D2, [`relation::KeptRows`]): the symbols were
    // counted over `derived`, read to the budget, so every row of it of a
    // kept symbol is kept, and each symbol counted has one.
    let kept = relation::KeptRows {
        counted: &derived.name().to_string(),
        row: "c.symbol AS symbol, c.id AS id, c.l1 AS l1, c.l2 AS l2, c.l3 AS l3, c.l4 AS l4",
        test: None,
        kept: symbols.name(),
    }
    .all();
    let sql = format!(
        "(SELECT DISTINCT d.symbol, d.id, d.l1, d.l2, d.l3, d.l4 FROM ({kept}) d) \
         UNION ALL (SELECT 0::bigint, 0::bigint, 0::bigint, 0::bigint, 0::bigint, 0::bigint \
         WHERE CASE WHEN {past_cap} THEN true WHEN {within_budget} THEN false \
         WHEN NOT ({steps}) THEN false ELSE {look} END) \
         UNION ALL (SELECT ({NOT_EVERY_INSTANCE_READ})::bigint, 0::bigint, 0::bigint, 0::bigint, 0::bigint, 0::bigint \
         WHERE CASE WHEN {past_cap} THEN false ELSE NOT ({within_budget}) END)",
    );
    relations.push(derived);
    relations.push(symbols);
    relations.push(other);
    With::new(relations, KeptOut { sql })
        .or_overflow_row("0::bigint, 0::bigint, 0::bigint, 0::bigint, 0::bigint, 0::bigint")
}

/// The steps of a derive's rows kept through a cover ([`covered`]).
const COVER_KEPT: &str = "derived_kept";
const COVER_ROWS: &str = "derived_rows";
const COVER_GATE: &str = "derived_gate";
const COVER_SET: &str = "derived_cover";
const COVER_FILL: &str = "derived_fill";

/// A DERIVE WHOSE SYMBOLS WERE READ WHOLE KEEPS A ROW OF EACH (unit D2,
/// [`relation::KeptRows`]).  Where the derive's last step reads every row
/// of symbols an earlier step found ([`COVER_KEPT`], `symbol`: the held
/// symbols of a marked child with braces, the symbols referred to of a
/// child along references), its rows to the budget (`plain`, [`COVER_ROWS`])
/// hold the symbols the executor happened to reach first: one symbol of
/// many rows can fill the budget alone.  So past the budget, the symbols
/// within the cap and one of them without a row among those
/// ([`relation::cover_gate`]), the rows kept are instead a row of each
/// (`cover`, [`COVER_SET`]: per symbol, its first row by the same read,
/// `LIMIT 1`) and the other rows to the budget (`fill`, [`COVER_FILL`]: the
/// same read without the cover's rows, `LIMIT` the budget less the
/// cover's), whatever the order.  The cover and the fill are read only
/// through the gate.  Each row kept is one the read keeps (the same read,
/// the same layers); a half of a partitioned read covers its own symbols,
/// and the halves' rows together cover theirs.  Returns the steps, the
/// rows kept (`derived`'s body) and the step that ran past the budget.
fn covered(
    kept: impl diesel::query_builder::QueryFragment<Pg> + Send + 'static,
    plain: impl diesel::query_builder::QueryFragment<Pg> + Send + 'static,
    cover: impl diesel::query_builder::QueryFragment<Pg> + Send + 'static,
    fill: impl diesel::query_builder::QueryFragment<Pg> + Send + 'static,
    cap: SymbolCap,
) -> (Vec<Relation>, relation::Spliced) {
    let gate = relation::cover_gate(
        COVER_KEPT,
        COVER_ROWS,
        cap.symbols().get(),
        cap.rows().get(),
    );
    let steps = vec![
        Relation::new(COVER_KEPT, kept),
        Relation::new(COVER_ROWS, plain),
        Relation::new(COVER_GATE, relation::Spliced::new().sql(gate)),
        Relation::new(COVER_SET, cover),
        Relation::new(COVER_FILL, fill),
    ];
    let rows = relation::Spliced::new().sql(relation::covered_rows(
        COVER_ROWS, COVER_GATE, COVER_SET, COVER_FILL,
    ));
    (steps, rows)
}

/// What an optional child keeps of what its parent's things reach (the
/// oracle's points 2 and 7, `DECISIONS.md` §4h).  A containment row reaches
/// the held instance, a reference row the named symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildKeeps {
    /// A statement that stands for instances, with braces or without, and
    /// a marked one without braces: the instances its parent's things hold,
    /// and every row of a symbol they refer to.  Nothing else of a held
    /// instance's symbol is read.
    Witnesses,
    /// A statement that says `symbol` and has braces: every row of each
    /// symbol it matched (a held instance's, a referred one), so that the
    /// lines in its braces start from every instance of them (unit W2's
    /// read, asked for by the mark since unit M2).
    Symbols,
}

/// HOW A DERIVE FROM PARENTS TAKES ITS DRIVERS (units F2, M2): what a given
/// row stands for.  What the derive reads from the drivers is the same
/// either way; only the drivers differ.
///
/// `by_symbol`: the given rows are a statement's that says `symbol`
/// (`DECISIONS.md` §4h): each stands for its symbol, every visible instance
/// of which is a place of it, as every place of a container is a place of
/// the container.  Unmarked, a given row stands for itself, or, a place of a
/// container, for the container (a container is one thing by nature).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drivers {
    /// A given row is its thing (unit W2): a place of a container stands
    /// for every place of it, and, `by_symbol`, an instance for every
    /// instance of its symbol (unit M2).  The statement's own derives (an
    /// optional statement's rows): lines are followed from things.
    Things { by_symbol: bool },
    /// The given rows as they are, a place of a container its one place, an
    /// instance of a marked statement its one instance.  What they lead to
    /// is true of their things and may be only some of it: where a given
    /// row's thing has a visible place not among the given rows (a place of
    /// its container; `by_symbol`, an instance of its symbol), the read is
    /// not whole (the mark row, as a cut is).  The reads made for notices: a
    /// notice is a hint, and a lower bound that says so is a sound one.
    Given { by_symbol: bool },
}

impl Drivers {
    /// Whether the given rows stand for their symbols.
    pub fn by_symbol(self) -> bool {
        match self {
            Drivers::Things { by_symbol } | Drivers::Given { by_symbol } => by_symbol,
        }
    }
}

/// A step read to `limit` rows ([`Relation::bounded`] at one less, so the
/// step reads `limit` rows and says it ran past its budget when it read
/// them all, as a read cut at `limit` is: [`ReadLimit::is_cut`]); unbounded
/// when the limit is.
fn read_to(relation: Relation, limit: ReadLimit) -> Relation {
    if limit == ReadLimit::UNLIMITED {
        relation
    } else {
        relation.bounded(limit.get() - 1)
    }
}

/// THE ROWS A DERIVE FROM PARENTS IS DRIVEN FROM, as the relation `drivers`
/// of one column, `id`, taken as `taken` says ([`Drivers`]).
///
/// [`Drivers::Things`] (unit W2; W1's point 4: a given container row stands
/// for its whole container): the given rows that are their own things,
/// and every visible place (row of type `Containment`, a bind) of each
/// container among them, read through its symbol by `symbol_instances
/// (symbol, instance_type, layer)` in a fenced `LATERAL`.  The two arms are
/// disjoint (`UNION ALL`), so the budget's `LIMIT` stops the read: the
/// places of the 1,001 largest containers of linux, 67,079, take 52 ms read
/// whole on dev (warm), 8 ms stopped at the budget (10,001); with `UNION`
/// the dedup read them all first (57 ms).  The places are read when the derive reads, not
/// kept and not counted against the row budget; bounded by `budget` (the
/// kept-rows budget: a place holds at least its file's own row, so a walk
/// from more places than that is past its budget anyway), past it the
/// derive is cut (the mark row of [`kept_to_cap`]).
///
/// One member of a partitioned read, the given row (`g`, the same
/// condition in both arms): a given row is the driver itself, or the key
/// to its container's places, which are restated by the walk under its own
/// member (so `p` is in subquery position).  So a place read through a
/// given row on the chain is the ephemeral half's, and a place on the chain
/// of a given root container is the arm of the walk's own row.
///
/// A MARKED DRIVER IS ITS SYMBOL (unit M2, `Drivers::Things { by_symbol:
/// true }`): a given row of a statement that says `symbol` stands for every
/// visible instance of its symbol, read as a container's places are, by
/// `symbol_instances (symbol, instance_type, layer)` in a fenced `LATERAL`
/// from the distinct symbols of the given rows, of any instance type (a
/// container's instances are its places), in one arm; bounded by the same
/// budget.
///
/// [`Drivers::Given`] (unit F2): the given rows, under the same one member,
/// and a second relation, `drivers_elsewhere`, that has a row when some
/// given row's thing has a visible place not given: a given row that is a
/// place (type `Containment`, a bind) of a container, or, `by_symbol`, any
/// given row (unit M2: a marked driver is one more thing kept in part); per
/// distinct such symbol among the given rows, one probe by
/// `symbol_instances (symbol, instance_type, layer)`, stopping at the first
/// such place, and the step at its first row
/// ([`Relation::not_whole_if_any`]).  The given row is the member (its one
/// condition again), the place is in subquery position: a chain place of a
/// given root container is found in an arm after the given row's, a root
/// place of a given chain place in the arm the given row drives.
pub(crate) fn drivers(
    sources: &[SymbolInstanceId],
    taken: Drivers,
    budget: ReadLimit,
    vis: &EphVisibility,
) -> (Relation, Option<Relation>) {
    let by_symbol = taken.by_symbol();
    let given = vis.pred("g.layer");
    let containment = || {
        EphSqlFragment::<diesel::sql_types::BigInt>::builder()
            .instance_type(crate::symbols::InstanceType::Containment)
            .build()
    };
    let ids = || InstanceSet::Ids(sources.to_vec()).holds("g.id");
    let place_visible = || {
        EphSqlFragment::<diesel::sql_types::Bool>::builder()
            .eph_visibility("p.layer", vis)
            .build()
    };
    // The rows of type `Containment` (a bind) alone, unless the given rows
    // stand for their symbols: then every row is a place of its thing.
    let of_type = |alias: &str, rows: relation::Spliced| -> relation::Spliced {
        if by_symbol {
            rows
        } else {
            rows.sql(format!(" AND {alias}.instance_type = "))
                .part(containment())
        }
    };
    if let Drivers::Given { .. } = taken {
        let body = relation::Spliced::new()
            .sql("SELECT g.id AS id FROM index.symbol_instances g WHERE ")
            .part(ids())
            .sql(" AND ")
            .part(given.clone());
        let elsewhere = of_type(
            "g",
            relation::Spliced::new()
                .sql(
                    "SELECT 1 AS elsewhere FROM (SELECT DISTINCT g.symbol FROM \
                     index.symbol_instances g WHERE ",
                )
                .part(ids()),
        )
        .sql(" AND ")
        .part(given)
        .sql(
            ") g CROSS JOIN LATERAL (SELECT 1 FROM index.symbol_instances p \
             WHERE p.symbol = g.symbol",
        );
        let elsewhere = of_type("p", elsewhere)
            .sql(" AND ")
            .part(place_visible())
            .sql(" AND NOT (")
            .part(InstanceSet::Ids(sources.to_vec()).holds("p.id"))
            .sql(") LIMIT 1) p");
        return (
            read_to(Relation::new("drivers", body), budget),
            Some(Relation::not_whole_if_any("drivers_elsewhere", elsewhere)),
        );
    }
    let places = |head: relation::Spliced| -> relation::Spliced {
        let head = of_type(
            "g",
            head.sql("SELECT p.id AS id FROM (SELECT DISTINCT g.symbol FROM index.symbol_instances g WHERE ")
                .part(ids()),
        )
        .sql(" AND ")
        .part(given.clone())
        .sql(
            ") g CROSS JOIN LATERAL (SELECT p.id FROM index.symbol_instances p \
             WHERE p.symbol = g.symbol",
        );
        of_type("p", head)
            .sql(" AND ")
            .part(place_visible())
            .sql(" OFFSET 0) p")
    };
    let body = if by_symbol {
        places(relation::Spliced::new())
    } else {
        places(
            relation::Spliced::new()
                .sql("(SELECT g.id AS id FROM index.symbol_instances g WHERE ")
                .part(ids())
                .sql(" AND g.instance_type <> ")
                .part(containment())
                .sql(" AND ")
                .part(given.clone())
                .sql(") UNION ALL ("),
        )
        .sql(")")
    };
    (read_to(Relation::new("drivers", body), budget), None)
}

/// THE ROWS OF AN OPTIONAL CHILD ALONG CONTAINMENT (units W2, M2): what the
/// places of the given things hold ([`drivers`], then the walk of the
/// has-children read, `build_has_children_query`, under the listing and the
/// statement's own predicate on the held row's symbol), kept to the read
/// cap ([`kept_to_cap`]):
///
/// - [`ChildKeeps::Witnesses`] (a child that stands for instances; a marked
///   one without braces): the held instances, one row per (place, held
///   instance) pair read to the kept-rows budget.  No other instance of a
///   held symbol is read;
/// - [`ChildKeeps::Symbols`] (a marked child with braces): the held SYMBOLS
///   (the walk, `held`, read to the kept-rows budget), then every visible
///   row of each by `symbol_instances (symbol, instance_type, layer)` in a
///   fenced `LATERAL`, within `within` when a probe resolved the statement,
///   read to the kept-rows budget (`init_module`: 9,714 rows, one symbol).
///
/// Partitioned: the given row, the walk's four tables and (with braces) the
/// row read are the members.  Each step only drops rows when bounded.
pub(crate) fn has_children_derive(
    sources: &[SymbolInstanceId],
    listing: &Traversal,
    filter: &NodePredicate,
    within: Option<&InstanceSet>,
    keeps: ChildKeeps,
    taken: Drivers,
    cap: SymbolCap,
    vis: &EphVisibility,
) -> With<KeptOut> {
    let (drivers, elsewhere) = drivers(sources, taken, cap.rows(), vis);
    let held_by = InstanceSet::Of(drivers.name().clone());
    let walk_of = || {
        let mut walk = build_has_children_query(&held_by, vis);
        if let Some(expr) = listing.compose_has_children(vis) {
            walk = walk.filter(expr);
        }
        // M4: restrict the held symbols to the receiver's own predicate
        // (separate channel; see FilterLeaf).
        if let Some(expr) = filter.compose_derive_has_children(vis) {
            walk = walk.filter(expr);
        }
        walk
    };
    match keeps {
        ChildKeeps::Witnesses => {
            let held = || {
                let mut walk = walk_of();
                if let Some(within) = within {
                    walk = walk.filter(within.holds("contained_instances.id"));
                }
                walk
            };
            // The walk again, for a held instance of a symbol not kept: the
            // extents of up to the budget of places, which nothing else
            // bounds, so read to the look's limit (unit H1).
            let other = held().select(diesel::dsl::sql::<diesel::sql_types::BigInt>(
                "contained_symbols.id AS symbol",
            ));
            let rows = held()
                .select(derived_columns(
                    "contained_symbols.id",
                    "contained_instances.id",
                    [
                        "symbols.layer",
                        "symbol_instances.layer",
                        "contained_symbols.layer",
                        "contained_instances.layer",
                    ],
                ))
                .limit(cap.rows().get());
            kept_to_cap(
                [Some(drivers), elsewhere].into_iter().flatten().collect(),
                rows,
                Other::Rows(other),
                cap,
            )
        }
        ChildKeeps::Symbols => {
            let held = read_to(
                Relation::new(
                    "held",
                    walk_of().select(diesel::dsl::sql::<(
                        diesel::sql_types::BigInt,
                        diesel::sql_types::BigInt,
                    )>(
                        "contained_symbols.id AS symbol, contained_symbols.layer AS symbol_layer",
                    )),
                ),
                cap.rows(),
            );
            // Every visible row of each held symbol (`symbols`, a select of
            // the distinct held symbols), each symbol's rows stopped at
            // `each` and the whole at `limit`; without the rows of `not`.
            let rows_of = |symbols: String, each: Option<i64>, not: Option<&str>, limit: String| {
                let mut rows = relation::Spliced::new()
                    .sql(format!(
                        "SELECT h.symbol AS symbol, x.id AS id, h.symbol_layer AS l1, \
                         x.layer AS l2, h.symbol_layer AS l3, x.layer AS l4 \
                         FROM ({symbols}) h CROSS JOIN LATERAL \
                         (SELECT x.id, x.layer FROM index.symbol_instances x \
                         WHERE x.symbol = h.symbol AND "
                    ))
                    .part(vis.pred("x.layer"));
                if let Some(within) = within {
                    rows = rows.sql(" AND ").part(within.holds("x.id"));
                }
                if let Some(not) = not {
                    rows = rows.sql(format!(
                        " AND NOT EXISTS (SELECT 1 FROM {not} v \
                         WHERE v.symbol = h.symbol AND v.id = x.id)"
                    ));
                }
                let each = each.map_or("OFFSET 0".to_string(), |n| format!("LIMIT {n}"));
                rows.sql(format!(" {each}) x LIMIT {limit}"))
            };
            // The held symbols, read whole (`held` within its budget): the
            // symbols the rows cover ([`covered`]).
            let kept = relation::Spliced::new().sql(format!(
                "SELECT DISTINCT symbol, symbol_layer FROM {}",
                held.name()
            ));
            let symbols = format!("SELECT symbol, symbol_layer FROM {COVER_KEPT}");
            let budget = cap.rows().get();
            // The rows to the budget as before the cover: their order is the
            // executor's, and a read that needs no cover keeps what it kept.
            let distinct = format!("SELECT DISTINCT symbol, symbol_layer FROM {}", held.name());
            let (cover_steps, rows) = covered(
                kept,
                rows_of(distinct, None, None, budget.to_string()),
                rows_of(symbols.clone(), Some(1), None, budget.to_string()),
                rows_of(
                    symbols.clone(),
                    None,
                    Some(COVER_SET),
                    format!("({budget} - (SELECT count(*) FROM {COVER_SET}))"),
                ),
                cap,
            );
            // The held symbols not kept, each read until its first row:
            // bounded by `held`, whole when it is read.
            let other = rows_of(
                format!("{symbols} WHERE {}", not_kept("symbol")),
                None,
                None,
                "1".to_string(),
            );
            let steps = [Some(drivers), elsewhere, Some(held)];
            let steps = steps.into_iter().flatten().chain(cover_steps).collect();
            kept_to_cap_of(steps, rows, Some(COVER_ROWS), Other::Probe(other), cap)
        }
    }
}

/// THE ROWS OF AN OPTIONAL CHILD ALONG REFERENCES: the symbols the places
/// of the given things refer to ([`drivers`], unit W2: a kept container
/// stands for its whole container), then every visible row of each, kept to
/// the read cap ([`kept_to_cap`]).  A reference names a symbol, so a child
/// keeps every row of a symbol referred to, with braces or without.
///
/// A REFERENCE IS READ ONCE, however many instances its target has.  What
/// comes out of this read is instances, and its limit counts them: the
/// references are read first, one row each (the `referenced` step, the
/// query the children family reads), then the instances of the symbols
/// they name, kept to the read cap.  It used to be one join, a row per
/// reference AND per instance of its target, with the limit on those rows:
/// `file("…/bt-bmc.c") { }` refers 331 times to symbols with 812 instances
/// between them, 2,373 rows against a limit of 1,001, so a complete answer
/// was cut and called incomplete.
///
/// This is a probe's question, "which instances do these parents refer
/// to", asked with this statement's filters, and it is bounded the way a
/// probe role is: the references read have a budget (`read_cap ×
/// PROBE_ROLE_ROWS_PER_CAP`), and a read that ran past it says "capped"
/// without looking further.  Combined visibility (`vis`) for the same
/// reason as there: the steps consult chain-visible rows (the second reads
/// instances the references do not join, and a listing's outer-parent
/// bound consults instances too, [`Traversal::outer_parent`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn refs_children_derive(
    sources: &[SymbolInstanceId],
    test: RefTest,
    pair: Option<&crate::db_diesel::pair_verdict::PairTest>,
    traversal: &ChildTraversal,
    filter: &NodePredicate,
    within: Option<&InstanceSet>,
    taken: Drivers,
    cap: SymbolCap,
    read_cap: usize,
    vis: &EphVisibility,
) -> Result<With<KeptOut>> {
    let (drivers, elsewhere) = drivers(sources, taken, cap.rows(), vis);
    let mut references = build_children_query(&InstanceSet::Of(drivers.name().clone()), test, vis);
    if let Some(expr) = traversal.compose_children(vis)? {
        references = references.filter(expr);
    }
    // M4: restrict the derived (ref) children to the receiver's own
    // predicate (canonical `symbols` is the child here).
    if let Some(expr) = filter.compose_derive_child(vis) {
        references = references.filter(expr);
    }
    // Both steps stay within what the probe found: the references read are
    // those naming one of its symbols, so a parent that refers to
    // everything does not spend the budget on the rest.
    if let Some(within) = within {
        references = references.filter(children_in_scope(within, vis));
    }
    let budget = match read_cap {
        0 => None,
        cap => Some((cap * PROBE_ROLE_ROWS_PER_CAP) as i64),
    };
    // A line decided on the pair (unit PA2): the references read with
    // their facts and parents, bounded, then the symbols of the pairs kept
    // ([`grouped_pairs`]); read through only when every reference was read.
    // Over two tables (unit TT1) the rows of the pairs are both tables'
    // ([`two_table_pair_rows`]), and the symbols shown those of the kept
    // pairs that show their symbol (the others show the held instances:
    // [`has_children_derive`]).
    //
    // Over two tables the same read shows both: a kept pair that shows its
    // symbol, every row of it; one that shows the held instances, those of
    // its listed rows (`pair_held`).  The pairs are gated once, in
    // `pair_kept` ([`grouped_pairs`]); no later step tests a count.
    let mut judged: Vec<Relation> = Vec::new();
    let mut judged_before: Vec<Relation> = Vec::new();
    let mut held: Option<Relation> = None;
    let (pair_rows, referenced) = match pair {
        Some(pair) => {
            let (before, rows) = listing_pair_rows(
                drivers.name(),
                test,
                traversal,
                filter,
                within,
                pair.two_tables(),
                vis,
            )?;
            judged_before = before;
            let grouped = grouped_pairs(rows, budget, taken.by_symbol(), pair, true, true);
            let kept = grouped.kept.name().clone();
            let shows = if pair.two_tables() {
                " AND k.shows"
            } else {
                ""
            };
            let shown = Relation::new(
                "pair_shown",
                relation::Spliced::new().sql(format!(
                    "SELECT k.to_symbol AS to_symbol FROM {kept} k WHERE k.listed{shows}"
                )),
            );
            if pair.two_tables() {
                held = Some(Relation::new(
                    "pair_held",
                    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                        .sql(
                            "SELECT r.held AS id, r.to_symbol AS symbol FROM pair_rows r \
                             WHERE r.contained AND r.listed AND (r.parent_symbol, ",
                        )
                        .thing_in("r", taken.by_symbol())
                        .sql(format!(
                            ", r.to_symbol) IN (SELECT k.parent_symbol, k.parent_thing, \
                             k.to_symbol FROM {kept} k WHERE NOT k.shows)"
                        ))
                        .build(),
                ));
            }
            let mut steps = grouped.steps();
            let rows = steps.remove(0);
            judged = steps;
            (Some(rows), shown)
        }
        None => {
            let referenced = Relation::new(
                "referenced",
                references.select(crate::schema_diesel::symbol_refs::to_symbol),
            );
            let referenced = match budget {
                None => referenced,
                Some(budget) => referenced.bounded(budget),
            };
            (None, referenced)
        }
    };
    // A grouped read is gated in its `pair_kept`; a plain one by its count.
    let complete_sql = match pair_rows {
        Some(_) => None,
        None => referenced.complete_sql(),
    };
    let shown_test = match &held {
        // The symbols first, as one set the read starts from (an `OR` of
        // two sets is no index condition: it read every instance), then
        // which rows of a held symbol are shown.
        Some(held) => format!(
            "symbols.id IN (SELECT to_symbol FROM {shown} UNION SELECT symbol FROM {held}) \
             AND ({} OR {})",
            referenced.name().holds("symbols.id", "to_symbol"),
            held.name().holds("symbol_instances.id", "id"),
            shown = referenced.name(),
            held = held.name()
        ),
        None => referenced.name().holds("symbols.id", "to_symbol"),
    };
    let instances_of = || {
        let mut instances = build_current_id_query(vis)
            .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&shown_test));
        if let Some(complete) = complete_sql.clone() {
            instances = instances.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&complete));
        }
        if let Some(within) = within {
            instances = instances.filter(within.holds("symbol_instances.id"));
        }
        instances
    };
    // The symbols referred to and not kept, each read to its first instance
    // (unit H1): driven from the symbols referred to (`COVER_KEPT`, read
    // whole when `referenced` is), so bounded by the references read, as
    // the held symbols of a marked child are; whole when it is read.
    let other = relation::Spliced::new()
        .sql(format!(
            "SELECT x.symbol FROM (SELECT symbol FROM {COVER_KEPT} WHERE {}) k \
             CROSS JOIN LATERAL (",
            not_kept("symbol")
        ))
        .part(
            instances_of()
                .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                    "symbols.id = k.symbol",
                ))
                .select(diesel::dsl::sql::<diesel::sql_types::BigInt>(
                    "symbols.id AS symbol",
                ))
                .limit(1),
        )
        .sql(") x LIMIT 1");
    let columns = || {
        derived_columns(
            "symbols.id",
            "symbol_instances.id",
            [
                "symbols.layer",
                "symbol_instances.layer",
                "symbols.layer",
                "symbol_instances.layer",
            ],
        )
    };
    // The instances kept to the read cap (unit U2): those of at most
    // `cap + 1` symbols, within the kept-rows budget, a row of each symbol
    // referred to first when they pass it ([`covered`]; the symbols
    // referred to are read whole when `referenced` is within its budget).
    let budget = cap.rows().get();
    let held_symbols = held
        .as_ref()
        .map(|held| format!(" UNION SELECT symbol FROM {}", held.name()))
        .unwrap_or_default();
    let kept = relation::Spliced::new().sql(format!(
        "SELECT DISTINCT to_symbol AS symbol FROM {}{}{held_symbols}",
        referenced.name(),
        complete_sql
            .clone()
            .map(|complete| format!(" WHERE {complete}"))
            .unwrap_or_default()
    ));
    let plain = instances_of().select(columns()).limit(budget);
    let cover = relation::Spliced::new()
        .sql(format!(
            "SELECT x.* FROM {COVER_KEPT} k CROSS JOIN LATERAL ("
        ))
        .part(
            instances_of()
                .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                    "symbols.id = k.symbol",
                ))
                .select(columns())
                .limit(1),
        )
        .sql(") x");
    let fill = relation::Spliced::new()
        .sql("SELECT * FROM (")
        .part(
            instances_of()
                .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&format!(
                    "NOT EXISTS (SELECT 1 FROM {COVER_SET} v \
                     WHERE v.symbol = symbols.id AND v.id = symbol_instances.id)"
                )))
                .select(columns()),
        )
        .sql(format!(
            ") f LIMIT ({budget} - (SELECT count(*) FROM {COVER_SET}))"
        ));
    let (cover_steps, instances) = covered(kept, plain, cover, fill, cap);
    let steps = [Some(drivers), elsewhere]
        .into_iter()
        .flatten()
        .chain(judged_before)
        .chain(pair_rows)
        .chain(judged)
        .chain(Some(referenced))
        .chain(held)
        .chain(cover_steps)
        .collect();
    Ok(kept_to_cap_of(
        steps,
        instances,
        Some(COVER_ROWS),
        Other::Probe(other),
        cap,
    ))
}

/// THE ROWS OF AN OPTIONAL PARENT ALONG CONTAINMENT (units W2, M2): the
/// rows that hold some visible instance of the THINGS of `children`, kept
/// to the read cap.  A containment row reaches the held instance
/// (`DECISIONS.md` §4h), so the instances a parent must hold are, per
/// child row:
///
/// - the row itself, when the children stand for instances and it is not a
///   container's (`child_instances`, the given row read by id: one step);
/// - every visible place of its container, when it is one (type
///   `Containment`, a bind: a container is one thing by nature);
/// - every visible instance of its symbol, when the children say `symbol`
///   (`by_symbol`; unit W2's read, asked for by the mark): `child_symbols`,
///   the children's symbols by their ids, then `child_instances`;
///
/// the places and instances read by `symbol_instances (symbol,
/// instance_type, layer)` in a fenced `LATERAL` (`init_module`: 9,714),
/// read to the kept-rows budget; then their containers, row by row
/// ([`containers_of_rows`]), under the listing and the statement's
/// predicate on the container, read to the kept-rows budget as the read was
/// before.  A row found holds one in its own interval, so it witnesses the
/// line: of a container, the places that hold one, never every place.  The
/// line selects the parent (unit BE): a row found has a body
/// ([`fragments::has_body`]), so a declaration holds nothing here (unless
/// the parent says `symbol`, `parents_by_symbol`, and the row's symbol has
/// a body: unit BS, `EphSqlBuilder::starts_line`); read for
/// what the line did not ask (`bodies` [`Bodies::Without`], unit BN), a row
/// found has none.
///
/// Partitioned: the given row and the instance read through its symbol are
/// the members (a chain row of a persistent symbol is the arm it drives).
/// A child row read as itself is its own instance, so it carries both
/// members' conditions: the persistent half and the given row's arm read
/// it, the instance's arm does not read it again.
#[allow(clippy::too_many_arguments)]
pub(crate) fn has_parents_derive(
    children: &[SymbolInstanceId],
    by_symbol: bool,
    parents_by_symbol: bool,
    listing: &Traversal,
    filter: &NodePredicate,
    within: Option<&InstanceSet>,
    bodies: Bodies,
    cap: SymbolCap,
    two: Option<&ParentPairs<'_>>,
    vis: &EphVisibility,
) -> With<KeptOut> {
    let containment = || {
        EphSqlFragment::<diesel::sql_types::BigInt>::builder()
            .instance_type(crate::symbols::InstanceType::Containment)
            .build()
    };
    // The given row's alias: `x` where the row is read as its own instance
    // too, so that both members' conditions name one column.
    let y = if by_symbol { "y" } else { "x" };
    let given = vis.pred(&format!("{y}.layer"));
    let symbols = relation::Spliced::new()
        .sql(format!(
            "SELECT DISTINCT {y}.symbol AS symbol FROM index.symbol_instances {y} WHERE "
        ))
        .part(InstanceSet::Ids(children.to_vec()).holds(&format!("{y}.id")))
        .sql(" AND ")
        .part(given.clone());
    let symbols = if by_symbol {
        symbols
    } else {
        symbols
            .sql(format!(" AND {y}.instance_type = "))
            .part(containment())
    };
    let symbols = Relation::new("child_symbols", symbols);
    let instance = vis.pred("x.layer");
    let columns = "x.id AS id, x.symbol AS symbol, x.object_id AS object_id, \
                   x.dfs_enter AS dfs_enter, x.nesting_level AS nesting_level, \
                   x.layer AS layer";
    let through_symbols = relation::Spliced::new()
        .sql(format!(
            "SELECT {columns} FROM {} d CROSS JOIN LATERAL \
             (SELECT x.* FROM index.symbol_instances x WHERE x.symbol = d.symbol AND ",
            symbols.name()
        ))
        .part(instance.clone());
    let through_symbols = if by_symbol {
        through_symbols
    } else {
        through_symbols
            .sql(" AND x.instance_type = ")
            .part(containment())
    }
    .sql(" OFFSET 0) x");
    let body = if by_symbol {
        through_symbols
    } else {
        relation::Spliced::new()
            .sql(format!(
                "(SELECT {columns} FROM index.symbol_instances x WHERE "
            ))
            .part(InstanceSet::Ids(children.to_vec()).holds("x.id"))
            .sql(" AND x.instance_type <> ")
            .part(containment())
            .sql(" AND ")
            .part(given)
            .sql(" AND ")
            .part(instance)
            .sql(") UNION ALL (")
            .part(through_symbols)
            .sql(")")
    };
    let instances = read_to(Relation::new("child_instances", body), cap.rows());
    // A TWO-TABLE LINE (unit TT1, `two`): the holders found are the
    // candidates (`pair_candidates`: the holder row and the held symbol), each
    // pair judged on every line from the places of its thing, of both tables
    // ([`two_table_lines_of_candidates`], [`grouped_pairs`]); a holder is kept
    // where its pair is, and only when every such line was read, unless
    // what is known true cannot change.  A holder shows the pair either way:
    // it holds an instance of the child.
    if let Some(two) = two {
        let mut candidates = containers_of_rows(
            instances.name(),
            diesel::dsl::sql::<(
                diesel::sql_types::BigInt,
                diesel::sql_types::Integer,
                diesel::sql_types::BigInt,
                diesel::sql_types::BigInt,
                diesel::sql_types::BigInt,
                diesel::sql_types::BigInt,
                diesel::sql_types::BigInt,
                diesel::sql_types::BigInt,
            )>(
                "container_instances.id AS id, container_instances.instance_type AS instance_type, \
                 container_instances.symbol AS parent_symbol, symbol_instances.symbol AS to_symbol, \
                 symbols.layer AS l1, symbol_instances.layer AS l2, \
                 container_symbols.layer AS l3, container_instances.layer AS l4",
            ),
            cap.rows(),
            vis,
        )
        .filter(bodies.of("container_instances", parents_by_symbol, vis));
        if let Some(expr) = listing.compose_has_parents(vis) {
            candidates = candidates.filter(expr);
        }
        if let Some(expr) = filter.compose_derive_has_parents(vis) {
            candidates = candidates.filter(expr);
        }
        if let Some(within) = within {
            candidates = candidates.filter(within.holds("container_instances.id"));
        }
        let candidates = Relation::new("pair_candidates", candidates);
        let grouped = grouped_pairs(
            two_table_lines_of_candidates(candidates.name(), parents_by_symbol, two.test, vis),
            two.budget,
            parents_by_symbol,
            two.pair,
            false,
            !two.pair.decides_under_a_cut(),
        );
        // The holders kept: read from the candidates, by their pair.
        let kept_key = |extra: &str| {
            EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                .sql("(c.parent_symbol, ")
                .thing_in("c", parents_by_symbol)
                .sql(format!(
                    ", c.to_symbol) IN (SELECT k.parent_symbol, k.parent_thing, k.to_symbol \
                     FROM {} k){extra}",
                    grouped.kept.name()
                ))
                .build()
        };
        let q = relation::Spliced::new()
            .sql(format!(
                "SELECT DISTINCT c.parent_symbol AS symbol, c.id AS id, c.l1 AS l1, c.l2 AS l2, \
                 c.l3 AS l3, c.l4 AS l4 FROM {} c WHERE ",
                candidates.name()
            ))
            .part(kept_key(""))
            .sql(format!(" LIMIT {}", cap.rows().get()));
        let other = relation::Spliced::new()
            .sql(format!(
                "SELECT c.parent_symbol AS symbol FROM {} c WHERE ",
                candidates.name()
            ))
            .part(kept_key(&format!(" AND {}", not_kept("c.parent_symbol"))))
            .sql(" LIMIT 1");
        let mut steps = vec![symbols, instances, candidates];
        steps.extend(grouped.steps());
        return kept_to_cap(steps, q, Other::Probe(other), cap);
    }
    let containers =
        |columns, limit| {
            // The line selects its parent (unit BE): a container is found only
            // through a place of it that has a body (or, `Bodies::Without`, only
            // through one that has none); a parent that says `symbol`, through
            // a row whose symbol has one (unit BS).
            let mut q = containers_of_rows(instances.name(), columns, limit, vis)
                .filter(bodies.of("container_instances", parents_by_symbol, vis));
            if let Some(expr) = listing.compose_has_parents(vis) {
                q = q.filter(expr);
            }
            // M4: restrict the derived containers to the receiver's own
            // predicate (`container_symbols` alias).
            if let Some(expr) = filter.compose_derive_has_parents(vis) {
                q = q.filter(expr);
            }
            if let Some(within) = within {
                q = q.filter(within.holds("container_instances.id"));
            }
            q
        };
    let q = containers(
        derived_columns(
            "container_symbols.id",
            "container_instances.id",
            [
                "symbols.layer",
                "symbol_instances.layer",
                "container_symbols.layer",
                "container_instances.layer",
            ],
        ),
        cap.rows(),
    );
    // The first container of a symbol not kept, read row by row of
    // `child_instances` (each row's containers stopped at the first such
    // one): bounded by `child_instances`, whole when it is read.
    let other = containers(
        derived_columns(
            "container_symbols.id",
            "container_instances.id",
            ["0", "0", "0", "0"],
        ),
        ReadLimit::rows(1),
    )
    .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&not_kept(
        "container_symbols.id",
    )));
    kept_to_cap(vec![symbols, instances], q, Other::Probe(other), cap)
}

/// A two-table line of a parents derive (unit TT1): the pair test, the
/// reference rows its pairs are made of, and the budget of those rows
/// (`read_cap × PROBE_ROLE_ROWS_PER_CAP`).
pub(crate) struct ParentPairs<'a> {
    pub(crate) pair: &'a crate::db_diesel::pair_verdict::PairTest,
    pub(crate) test: RefTest,
    pub(crate) budget: Option<i64>,
}

/// What a derive read (unit D1): the instances it kept, sorted, each once,
/// cut unless whole, and what its cut says is missing ([`CapOutcome`], as
/// the lone read and the compiled core say it): symbols (`Cut`), or, every
/// symbol found, some of their rows (`InPart`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Derived {
    pub ids: Operand<SymbolInstanceId>,
    pub outcome: CapOutcome,
}

impl Derived {
    fn of(ids: Vec<SymbolInstanceId>, outcome: CapOutcome) -> Self {
        Self {
            ids: Operand::canonical(ids, outcome.is_cut()),
            outcome,
        }
    }
}

/// The instances a derive kept ([`kept_to_cap`]'s rows, both halves of a
/// partitioned read merged) and what they are: cut by a cut mark, or more
/// symbols than the cap among them (each half keeps the rows of at most
/// `cap + 1` symbols; together they may have more, which only a statement
/// past the cap has); else not every instance read by an in-part mark, or more rows
/// than the budget among them (each half found every symbol it reaches, so
/// together they have every symbol); else whole.  Fails on a row of a layer
/// the request does not see.
pub(crate) fn derived_ids(
    rows: &[DerivedRow],
    cap: SymbolCap,
    eph_ids: &[i64],
    what: &str,
) -> Result<(Vec<SymbolInstanceId>, CapOutcome)> {
    let (mut cut, mut not_every_instance_read) = (false, false);
    let mut ids = Vec::with_capacity(rows.len());
    let mut symbols = std::collections::HashSet::new();
    for &(symbol, id, l1, l2, l3, l4) in rows {
        if id == relation::PROBE_OVERFLOW {
            match symbol {
                NOT_EVERY_INSTANCE_READ => not_every_instance_read = true,
                _ => cut = true,
            }
            continue;
        }
        if [l1, l2, l3, l4].iter().any(|l| is_eph_leak(*l, eph_ids)) {
            tracing::error!(?eph_ids, "layer leak in {what}");
            anyhow::bail!("internal error: ephemeral layer isolation violation");
        }
        symbols.insert(symbol);
        ids.push(SymbolInstanceId::from(id));
    }
    let outcome = match (cut, not_every_instance_read) {
        (true, _) => CapOutcome::Cut,
        (false, true) => CapOutcome::InPart.and(cap.outcome(symbols.len(), ids.len())),
        (false, false) => cap.outcome(symbols.len(), ids.len()),
    };
    Ok((ids, outcome))
}

impl Index {
    /// Query child instance IDs directly from DB given parent instance IDs.
    ///
    /// `within` is what a probe already found for the statement being derived
    /// (see `ProbeFacts::resolved`): every instance the statement
    /// can have, at most the cap of them.  The derive then answers "which of
    /// THESE do the parents hold or refer to", in SQL, so it is bounded by
    /// what the statement is and not by what one neighbour reaches.  `None`
    /// when no probe resolved the statement: the read is the neighbour's
    /// whole side, under the limit.
    ///
    /// `edge` is the edge being derived along: containment if it accepts it,
    /// and the references that pass its test.  A given row is its thing: a
    /// container row stands for every place of its container, a row of a
    /// statement that says `symbol` for every instance of its symbol
    /// ([`drivers`]).  `keeps` is what the derived statement keeps of what
    /// it reaches ([`ChildKeeps`]: the held instances, or, marked with
    /// braces, every row of the held symbols; references name symbols, so
    /// every row of a symbol referred to either way).  `drivers` is what a
    /// given row stands for ([`Drivers`]): its thing for the statement's own
    /// derives, itself for a notice's, which is then not whole where a given
    /// row's thing has a place not given.  `traversal` is how the read walks
    /// from the parents (what an optional statement shows, or what it left
    /// out), with the outer-parent bound of its references read; `filter` is
    /// the derived statement's own predicate, on the children.
    ///
    /// The ids come back sorted, each once, and cut when a read hit its
    /// limit.
    pub async fn find_child_instance_ids(
        &self,
        parents: &Operand<SymbolInstanceId>,
        edge: impl Into<DeriveLine>,
        traversal: &ChildTraversal,
        filter: &NodePredicate,
        keeps: ChildKeeps,
        drivers: Drivers,
        within: Option<&Set<SymbolInstanceId, Whole>>,
        eph: &EphContext,
    ) -> Result<Derived> {
        let line: DeriveLine = edge.into();
        let edge = line.edge;
        let within: Option<InstanceSet> = within.map(canonical_instance_set);
        // Canonical binds: callers pass selection-order ids; the SQL cache
        // keys on rendered binds, so sort+dedup for run-stable keys (see
        // find_edges_between).
        let source_ids = derive_sources(parents);
        let parent_ids: &[SymbolInstanceId] = &source_ids;

        let visible_ids = eph.visible_ids();
        let eph_ids: &[i64] = &visible_ids;
        // What the read cap counts (unit U2): symbols, each with every row
        // the derive has of it, the rows bounded by the kept-rows budget;
        // `read_cap == 0` disables both (see `SymbolCap`).
        let cap = SymbolCap::of(eph);
        let mut all_ids: Vec<SymbolInstanceId> = Vec::new();
        // Discovery-capping signal: if any branch's read hit the safety
        // limit, the id set is truncated.  A downstream filter (applied by
        // `find_symbol_by_instance_id`, which re-reads these ids) can shrink
        // the survivors below the cap, so the by-id re-read alone cannot
        // re-detect the truncation — carry it out explicitly, with what it
        // says is missing (unit D1).
        let mut outcome = CapOutcome::Whole;

        // A two-table line is read in one read, below: its pairs show the
        // held instances or the symbol (unit TT1, [`refs_children_derive`]).
        let two_tables = line.pair.as_ref().is_some_and(|pair| pair.two_tables());
        if edge.has() && !two_tables {
            let _span = tracing::info_span!(
                "find_child_instance_ids_has",
                source_count = parent_ids.len(),
                eph_count = eph_ids.len(),
            )
            .entered();
            let t0 = std::time::Instant::now();
            // The partitioned reads take the traversal without the
            // outer-parent bound (`ChildTraversal`): it is not a test on the
            // rows they join.  The places of the given things hold the
            // children; what the statement keeps of them is `keeps` (unit
            // W2), kept to the read cap (unit U2).
            let listing = traversal.traversal();
            let results: Vec<DerivedRow> = self
                .cached_load_partitioned(eph, None, |vis| {
                    has_children_derive(
                        &source_ids,
                        listing,
                        filter,
                        within.as_ref(),
                        keeps,
                        drivers,
                        cap,
                        vis,
                    )
                })
                .await
                .map_err(|e| anyhow::anyhow!("Failed to find has-child instance IDs: {}", e))?;
            tracing::info!(
                elapsed_ms = t0.elapsed().as_millis() as u64,
                result_rows = results.len(),
                "find_child_instance_ids (has) completed",
            );
            let (ids, read) = derived_ids(&results, cap, eph_ids, "find_child_instance_ids (has)")?;
            outcome = outcome.and(read);
            all_ids.extend(ids);
        }

        if let Some(test) = edge.refs() {
            let _span = tracing::info_span!(
                "find_child_instance_ids_refs",
                source_count = parent_ids.len(),
                eph_count = eph_ids.len(),
            )
            .entered();
            let t0 = std::time::Instant::now();

            // What the places of the given things refer to, every row of
            // each symbol named ([`refs_children_derive`]).
            let vis = EphVisibility::combined(eph);
            let read = refs_children_derive(
                &source_ids,
                test,
                line.pair.as_ref(),
                traversal,
                filter,
                within.as_ref(),
                drivers,
                cap,
                eph.read_cap(),
                &vis,
            )?;
            let results: std::sync::Arc<Vec<DerivedRow>> = self
                .cached_load(read)
                .await
                .map_err(|e| anyhow::anyhow!("Failed to find ref-child instance IDs: {}", e))?;
            let (ids, read) =
                derived_ids(&results, cap, eph_ids, "find_child_instance_ids (refs)")?;
            tracing::info!(
                elapsed_ms = t0.elapsed().as_millis() as u64,
                result_rows = results.len(),
                ?read,
                "find_child_instance_ids (refs) completed",
            );
            outcome = outcome.and(read);
            all_ids.extend(ids);
        }

        Ok(Derived::of(all_ids, outcome))
    }

    /// Query parent instance IDs directly from DB given child instance IDs;
    /// `traversal` and `filter` as in [`Self::find_child_instance_ids`].  A
    /// given row stands for its thing (`DECISIONS.md` §4h, unit M2): itself,
    /// every place of its container, or, `by_symbol` (the children's
    /// statement says `symbol`), every instance of its symbol.  The parents
    /// are the rows that hold an instance of the children's things, or refer
    /// to the children's symbols, each row one that witnesses the line
    /// ([`has_parents_derive`]; a reference names a symbol, and the rows
    /// around it are kept).  The line SELECTS the parent (`DECISIONS.md`
    /// §4j, unit BE): a parent row is found only where it has a body
    /// ([`fragments::has_body`]): a prototype, an `extern`, a comment and a
    /// file nothing read are never the parent found, unless the parents'
    /// statement says `symbol` (`parents_by_symbol`) and the row's symbol
    /// has a body (unit BS: the symbol is asked as a whole).
    pub async fn find_parent_instance_ids(
        &self,
        children: &Operand<SymbolInstanceId>,
        by_symbol: bool,
        parents_by_symbol: bool,
        edge: impl Into<DeriveLine>,
        traversal: &Traversal,
        filter: &NodePredicate,
        within: Option<&Set<SymbolInstanceId, Whole>>,
        eph: &EphContext,
    ) -> Result<Derived> {
        self.parent_instance_ids(
            children,
            by_symbol,
            parents_by_symbol,
            edge.into(),
            traversal,
            filter,
            within,
            Bodies::With,
            None,
            eph,
        )
        .await
    }

    /// WHAT A LINE THAT SELECTS ITS PARENT DID NOT ASK (unit BN;
    /// `DECISIONS.md` §4j): [`Self::find_parent_instance_ids`] with the
    /// body test turned round, the parent rows that relate to the children
    /// and have NO body ([`Bodies::Without`]).  The same read, bounded the
    /// same way (the read cap in symbols, the kept-rows budget): what the
    /// notices of what was not asked count.
    ///
    /// BOUNDED BY ROWS READ, not by what it finds: at most `references`
    /// references to the children's symbols are looked at (`unasked_refs`,
    /// read before the declarations around them), and the rows found are
    /// kept to `eph`'s read cap.  Past either, the derive is cut: what it
    /// found is true, and there may be more.  A target with hundreds of
    /// thousands of references (`u32`) has its declarations without a body
    /// spread thin among them, and reading until enough were found read
    /// them all (155,604 references, 0.8 s on the kernel).
    pub async fn find_unasked_parent_instance_ids(
        &self,
        children: &Operand<SymbolInstanceId>,
        by_symbol: bool,
        edge: Edge,
        traversal: &Traversal,
        filter: &NodePredicate,
        references: u64,
        eph: &EphContext,
    ) -> Result<Derived> {
        self.parent_instance_ids(
            children,
            by_symbol,
            false,
            edge.into(),
            traversal,
            filter,
            None,
            Bodies::Without,
            Some(references as i64),
            eph,
        )
        .await
    }

    /// [`Self::find_parent_instance_ids`], taking the parent rows `bodies`
    /// says.
    #[allow(clippy::too_many_arguments)]
    async fn parent_instance_ids(
        &self,
        children: &Operand<SymbolInstanceId>,
        by_symbol: bool,
        parents_by_symbol: bool,
        line: DeriveLine,
        traversal: &Traversal,
        filter: &NodePredicate,
        within: Option<&Set<SymbolInstanceId, Whole>>,
        bodies: Bodies,
        references: Option<i64>,
        eph: &EphContext,
    ) -> Result<Derived> {
        let edge = line.edge;
        // A two-table line (unit TT1) finds its candidates by its driver
        // alone, each table the driver reads (`EdgeNf::driver`: what is
        // known true; every row its pairs are made of otherwise): a held
        // instance is shown only by a conjunction with `has`, whose driver
        // is `has`.
        let two = line.pair.as_ref().filter(|pair| pair.two_tables());
        let drives = match two {
            Some(pair) if pair.keep == crate::db_diesel::pair_verdict::PairKeep::Sure => {
                pair.nf.driver()
            }
            _ => edge,
        };
        // See `find_child_instance_ids`: what a probe found for the statement
        // being derived, when one did.
        let within: Option<InstanceSet> = within.map(canonical_instance_set);
        // Canonical binds: callers pass selection-order ids; the SQL cache
        // keys on rendered binds, so sort+dedup for run-stable keys.
        let source_ids = derive_sources(children);
        let child_ids: &[SymbolInstanceId] = &source_ids;
        let sources = InstanceSet::Ids(source_ids.clone());

        let visible_ids = eph.visible_ids();
        let eph_ids: &[i64] = &visible_ids;
        // What the read cap counts (unit U2): symbols, each with every row
        // the derive has of it, the rows bounded by the kept-rows budget;
        // `read_cap == 0` disables both (see `SymbolCap`).
        let cap = SymbolCap::of(eph);
        // A LINE DECIDED ON THE PAIR BETWEEN TWO WHOLE SETS (the parents
        // `within`, the children): its lines read by the children's
        // symbols, restricted to the parents' places ([`pair_lines_between`]),
        // in one read under combined visibility; a parent row is one of
        // those lines' places whose pair is kept (a reference row only where
        // the pair shows its symbol, over two tables).
        if let (Some(pair), Some(InstanceSet::Ids(parents))) = (&line.pair, &within) {
            let vis = EphVisibility::combined(eph);
            let (places, elsewhere) = drivers(
                parents,
                Drivers::Things {
                    by_symbol: parents_by_symbol,
                },
                cap.rows(),
                &vis,
            );
            let test = pair
                .rows(edge)
                .refs()
                .expect("a pair expression reads references");
            let (before, rows) =
                pair_lines_between(places.name(), &sources, test, pair.two_tables(), &vis);
            let budget = match eph.read_cap() {
                0 => None,
                cap => Some((cap * PROBE_ROLE_ROWS_PER_CAP) as i64),
            };
            let grouped = grouped_pairs(
                rows,
                budget,
                parents_by_symbol,
                pair,
                false,
                !pair.decides_under_a_cut(),
            );
            let shown = if pair.two_tables() {
                " AND (r.contained OR k.shows)"
            } else {
                ""
            };
            let found = |columns: &str, extra: &str| {
                EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                    .sql(format!(
                        "SELECT {columns} FROM pair_rows r JOIN index.symbol_instances i \
                         ON i.id = r.id JOIN index.symbols s ON s.id = i.symbol WHERE "
                    ))
                    .eph_visibility("i.layer", &vis)
                    .sql(" AND ")
                    .eph_visibility("s.layer", &vis)
                    .sql(" AND (r.parent_symbol, ")
                    .thing_in("r", parents_by_symbol)
                    .sql(format!(
                        ", r.to_symbol) IN (SELECT k.parent_symbol, k.parent_thing, k.to_symbol \
                         FROM {} k WHERE TRUE{}){extra}",
                        grouped.kept.name(),
                        shown
                    ))
                    .build()
            };
            // A holder is shown whatever the pair shows (it holds an
            // instance of the child); a reference row where the pair shows
            // its symbol.
            let q = relation::Spliced::new()
                .sql("SELECT DISTINCT d.symbol, d.id, d.l1, d.l2, d.l3, d.l4 FROM (")
                .part(found(
                    "s.id AS symbol, i.id AS id, s.layer AS l1, i.layer AS l2, s.layer AS l3, \
                     i.layer AS l4",
                    "",
                ))
                .sql(") d")
                .sql(format!(" LIMIT {}", cap.rows().get()));
            let other = relation::Spliced::new().part(found("s.id AS symbol", ""));
            let mut steps = vec![places];
            steps.extend(elsewhere);
            steps.extend(before);
            steps.extend(grouped.steps());
            let read = kept_to_cap(steps, q, Other::Rows(other), cap);
            let results = self
                .cached_load(read)
                .await
                .map_err(|e| anyhow::anyhow!("Failed to find pair parent instance IDs: {}", e))?;
            let (ids, read) =
                derived_ids(&results, cap, eph_ids, "find_parent_instance_ids (pair)")?;
            return Ok(Derived::of(ids, read));
        }
        let mut all_ids: Vec<SymbolInstanceId> = Vec::new();
        // See `find_child_instance_ids`: carry the truncation signal out because
        // a downstream filter can hide it from the by-id re-read.
        let mut outcome = CapOutcome::Whole;

        if let Some(test) = drives.refs() {
            let _span = tracing::info_span!(
                "find_parent_instance_ids_refs",
                source_count = child_ids.len(),
                eph_count = eph_ids.len(),
            )
            .entered();
            let t0 = std::time::Instant::now();
            // The enclosing instances kept to the read cap (unit U2): those
            // of at most `cap + 1` symbols, within the kept-rows budget.
            let results: Vec<DerivedRow> = self
                .cached_load_partitioned(eph, None, |vis| {
                    // The instances named, not their symbols bound: this
                    // caller holds ids only, and bound symbols planned worse
                    // here (`references_to.rs`, `build_parents_query`).
                    // A line decided on the pair is driven by its driver
                    // (`EdgeNf::driver`, what is known true; every row it is
                    // made of otherwise): the parents found are candidates,
                    // judged below on all their lines.
                    let test = match &line.pair {
                        Some(pair)
                            if pair.keep == crate::db_diesel::pair_verdict::PairKeep::Sure =>
                        {
                            pair.nf
                                .driver()
                                .refs()
                                .expect("a group expression reads references")
                        }
                        _ => test,
                    };
                    let parents = || {
                        // The line selects its parent (unit BE): only a
                        // declaration that has a body is found (or,
                        // `Bodies::Without`, only one that has none); of a
                        // parent that says `symbol`, one whose symbol has one
                        // (unit BS).
                        let mut q = build_parents_query((&sources).into(), test, vis)
                            .filter(bodies.of("parent_decls", parents_by_symbol, vis));
                        if let Some(expr) = traversal.compose_parents(vis) {
                            q = q.filter(expr);
                        }
                        // M4: restrict the derived (ref) parents to the
                        // receiver's own predicate (`parent_symbols` alias).
                        if let Some(expr) = filter.compose_derive_parent(vis) {
                            q = q.filter(expr);
                        }
                        if let Some(within) = &within {
                            q = q.filter(within.holds("parent_decls.id"));
                        }
                        // Only the references a bounded read looked at.
                        if references.is_some() {
                            q = q.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                                "symbol_refs.id IN (SELECT id FROM unasked_refs)",
                            ));
                        }
                        q
                    };
                    // The references looked at, to the budget.
                    let looked: Vec<Relation> = references
                        .map(|budget| {
                            let refs = EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                                .sql("SELECT r.id AS id FROM index.symbol_refs r WHERE ")
                                .targets_symbols_of(
                                    "r",
                                    "ut",
                                    (&sources).into(),
                                    vis,
                                    fragments::Hint::Index,
                                )
                                .sql(" AND ")
                                .eph_visibility("r.layer", vis)
                                .build();
                            Relation::new("unasked_refs", refs).bounded(budget)
                        })
                        .into_iter()
                        .collect();
                    // A line decided on the pair (unit PA2): the
                    // references to the children's symbols with their facts
                    // and parents, bounded, grouped by pair; a parent row is
                    // found where its pair is kept, and only when every such
                    // reference was read ([`grouped_pairs`]).
                    if let Some(pair) = &line.pair {
                        let budget = match eph.read_cap() {
                            0 => None,
                            cap => Some((cap * PROBE_ROLE_ROWS_PER_CAP) as i64),
                        };
                        // THE CANDIDATES (parent row, the symbol it names),
                        // found by the driver, bounded: past the budget the
                        // derive is cut (the overflow row), and the
                        // candidates in hand are still judged exactly.
                        let candidates = Relation::new(
                            "pair_candidates",
                            parents().select(diesel::dsl::sql::<CandidateRowsSql>(&format!(
                                "{PAIR_ROWS}, symbol_refs.layer AS l1, parent_decls.layer AS l2, \
                                 parent_symbols.layer AS l3, parent_decls.layer AS l4"
                            ))),
                        );
                        // Half the budget: their lines, read below to the
                        // whole budget, then fit, and the candidates in hand
                        // are decided (with `refs` as the driver they are
                        // the candidates' own rows and more).
                        let candidates = match budget {
                            Some(budget) => candidates.bounded(budget / 2),
                            None => candidates,
                        };
                        let reads = pair.rows(line.edge).refs().expect("references");
                        let gated = !pair.decides_under_a_cut();
                        let grouped = if pair.two_tables() {
                            grouped_pairs(
                                two_table_lines_of_candidates(
                                    candidates.name(),
                                    parents_by_symbol,
                                    reads,
                                    vis,
                                ),
                                budget,
                                parents_by_symbol,
                                pair,
                                false,
                                gated,
                            )
                        } else {
                            grouped_pairs(
                                lines_of_candidates(
                                    candidates.name(),
                                    parents_by_symbol,
                                    reads,
                                    vis,
                                ),
                                budget,
                                parents_by_symbol,
                                pair,
                                false,
                                gated,
                            )
                        };
                        // THE PARENTS KEPT, read from the candidates by
                        // their pair (one gate, in `pair_kept`); over two
                        // tables a reference shows only a pair that shows
                        // its symbol (unit TT1).
                        let shown = if pair.two_tables() {
                            " WHERE k.shows"
                        } else {
                            ""
                        };
                        let kept_key = |extra: String| {
                            EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                                .sql("(c.parent_symbol, ")
                                .thing_in("c", parents_by_symbol)
                                .sql(format!(
                                    ", c.to_symbol) IN (SELECT k.parent_symbol, k.parent_thing, \
                                     k.to_symbol FROM {} k{shown}){extra}",
                                    grouped.kept.name()
                                ))
                                .build()
                        };
                        let q = relation::Spliced::new()
                            .sql(format!(
                                "SELECT DISTINCT c.parent_symbol AS symbol, c.id AS id, \
                                 c.l1 AS l1, c.l2 AS l2, c.l3 AS l3, c.l4 AS l4 FROM {} c WHERE ",
                                candidates.name()
                            ))
                            .part(kept_key(String::new()))
                            .sql(format!(" LIMIT {}", cap.rows().get()));
                        let other = relation::Spliced::new()
                            .sql(format!(
                                "SELECT c.parent_symbol AS symbol FROM {} c WHERE ",
                                candidates.name()
                            ))
                            .part(kept_key(String::new()));
                        let mut looked = looked;
                        looked.push(candidates);
                        looked.extend(grouped.steps());
                        return kept_to_cap(looked, q, Other::Rows(other), cap);
                    }
                    // The declarations around the references to the
                    // children's symbols again, for one of a symbol not
                    // kept: every reference to them, which nothing else
                    // bounds, so read to the look's limit (unit H1).
                    let other = parents().select(diesel::dsl::sql::<diesel::sql_types::BigInt>(
                        "parent_decls.symbol AS symbol",
                    ));
                    let q = parents()
                        .select(derived_columns(
                            "parent_decls.symbol",
                            "parent_decls.id",
                            [
                                "symbol_refs.layer",
                                "parent_decls.layer",
                                "parent_symbols.layer",
                                "parent_decls.layer",
                            ],
                        ))
                        .limit(cap.rows().get());
                    kept_to_cap(looked, q, Other::Rows(other), cap)
                })
                .await
                .map_err(|e| anyhow::anyhow!("Failed to find ref-parent instance IDs: {}", e))?;
            tracing::info!(
                elapsed_ms = t0.elapsed().as_millis() as u64,
                result_rows = results.len(),
                "find_parent_instance_ids (refs) completed",
            );
            let (ids, read) =
                derived_ids(&results, cap, eph_ids, "find_parent_instance_ids (refs)")?;
            outcome = outcome.and(read);
            all_ids.extend(ids);
        }

        if drives.has() {
            let _span = tracing::info_span!(
                "find_parent_instance_ids_has",
                source_count = child_ids.len(),
                eph_count = eph_ids.len(),
            )
            .entered();
            let t0 = std::time::Instant::now();
            // The rows that hold an instance of the children's THINGS (unit
            // M2; of their symbols where they say `symbol`), kept to the
            // read cap (unit U2): of a container, the places that hold one.
            let results: Vec<DerivedRow> = match two {
                // A two-table line (unit TT1): read whole, under combined
                // visibility; the holders found are candidates, each judged
                // on every line of its pair.
                Some(pair) => {
                    let vis = EphVisibility::combined(eph);
                    let judged = ParentPairs {
                        pair,
                        test: pair
                            .rows(edge)
                            .refs()
                            .expect("a two-table expression reads references"),
                        budget: match eph.read_cap() {
                            0 => None,
                            cap => Some((cap * PROBE_ROLE_ROWS_PER_CAP) as i64),
                        },
                    };
                    let read = has_parents_derive(
                        &source_ids,
                        by_symbol,
                        parents_by_symbol,
                        traversal,
                        filter,
                        within.as_ref(),
                        bodies,
                        cap,
                        Some(&judged),
                        &vis,
                    );
                    self.cached_load(read)
                        .await
                        .map(|rows| rows.as_ref().clone())
                }
                None => {
                    self.cached_load_partitioned(eph, None, |vis| {
                        has_parents_derive(
                            &source_ids,
                            by_symbol,
                            parents_by_symbol,
                            traversal,
                            filter,
                            within.as_ref(),
                            bodies,
                            cap,
                            None,
                            vis,
                        )
                    })
                    .await
                }
            }
            .map_err(|e| anyhow::anyhow!("Failed to find has-parent instance IDs: {}", e))?;
            tracing::info!(
                elapsed_ms = t0.elapsed().as_millis() as u64,
                result_rows = results.len(),
                "find_parent_instance_ids (has) completed",
            );
            let (ids, read) =
                derived_ids(&results, cap, eph_ids, "find_parent_instance_ids (has)")?;
            outcome = outcome.and(read);
            all_ids.extend(ids);
        }

        Ok(Derived::of(all_ids, outcome))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A DERIVE KEEPS THE ROWS OF AT MOST CAP + 1 SYMBOLS (unit U2): the
    /// rows read to the kept-rows budget (10 × the cap), the symbols kept
    /// to the cap, the rows of those symbols; no order.  Two marks (unit
    /// D1): cut past the cap in symbols, or past the budget in rows with a
    /// symbol not kept past it, looked for only then and only when every
    /// step before was read whole, in that order (a `CASE`, not an `AND`);
    /// in part past the budget within the cap.
    #[test]
    fn a_derive_keeps_the_rows_of_at_most_cap_symbols() {
        let cap = SymbolCap::of_limit(ReadLimit::one_more_than(8));
        let rows = relation::Spliced::new().sql("SELECT 1 AS symbol, 2 AS id LIMIT 81");
        let other = relation::Spliced::new().sql("SELECT 3 AS symbol LIMIT 1");
        let step = Relation::new("step", relation::Spliced::new().sql("SELECT 1")).bounded(4);
        let sql = format!(
            "{}",
            diesel::debug_query::<Pg, _>(&kept_to_cap(vec![step], rows, Other::Probe(other), cap))
        );
        for step in [
            ", derived AS MATERIALIZED (SELECT 1 AS symbol, 2 AS id LIMIT 81) ",
            ", derived_symbols AS MATERIALIZED (SELECT DISTINCT d.symbol AS symbol FROM derived d LIMIT 9) ",
            ", derived_other AS MATERIALIZED (SELECT 3 AS symbol LIMIT 1) ",
            "(SELECT DISTINCT d.symbol, d.id, d.l1, d.l2, d.l3, d.l4 FROM (SELECT c.symbol AS symbol, \
             c.id AS id, c.l1 AS l1, c.l2 AS l2, c.l3 AS l3, c.l4 AS l4 FROM derived c \
             WHERE (c.symbol IN (SELECT symbol FROM derived_symbols)) IS TRUE) d)",
            "WHERE CASE WHEN (SELECT count(*) FROM derived_symbols) >= 9 THEN true \
             WHEN (SELECT count(*) FROM derived) < 81 THEN false \
             WHEN NOT ((SELECT count(*) FROM step) <= 4) THEN false \
             ELSE EXISTS (SELECT 1 FROM derived_other) END)",
            "(SELECT (-1)::bigint, 0::bigint, 0::bigint, 0::bigint, 0::bigint, 0::bigint \
             WHERE CASE WHEN (SELECT count(*) FROM derived_symbols) >= 9 THEN false \
             ELSE NOT ((SELECT count(*) FROM derived) < 81) END)",
            "WHERE (SELECT count(*) FROM step) > 4)",
        ] {
            assert!(sql.contains(step), "{step}: {sql}");
        }
        assert!(!sql.contains("ORDER BY"), "{sql}");
    }

    /// A LOOK THAT NOTHING BOUNDS HAS A BUDGET (unit H1): the last step's
    /// rows read to the look's limit (twice the row budget, one more), the
    /// test of a symbol not kept outside it; cut when it finds one or reads
    /// to the limit, the count read only when it found none (a `CASE`).  A
    /// look bounded by an earlier step is read as it was.
    #[test]
    fn a_look_reads_the_last_step_to_its_own_limit() {
        let cap = SymbolCap::of_limit(ReadLimit::one_more_than(8));
        let rows = || relation::Spliced::new().sql("SELECT 1 AS symbol, 2 AS id LIMIT 81");
        let step = relation::Spliced::new().sql("SELECT 3 AS symbol FROM t");
        let sql = format!(
            "{}",
            diesel::debug_query::<Pg, _>(&kept_to_cap(vec![], rows(), Other::Rows(step), cap))
        );
        for part in [
            ", derived_other AS MATERIALIZED (SELECT 3 AS symbol FROM t LIMIT 161) ",
            "ELSE CASE WHEN EXISTS (SELECT 1 FROM derived_other o \
             WHERE NOT (o.symbol IN (SELECT symbol FROM derived_symbols))) THEN true \
             ELSE (SELECT count(*) FROM derived_other) >= 161 END END)",
        ] {
            assert!(sql.contains(part), "{part}: {sql}");
        }
        assert!(
            !sql.contains("(SELECT count(*) FROM derived_other) > 160"),
            "the look is no overflow of the read: {sql}"
        );
        let probe = relation::Spliced::new().sql("SELECT 3 AS symbol LIMIT 1");
        let sql = format!(
            "{}",
            diesel::debug_query::<Pg, _>(&kept_to_cap(vec![], rows(), Other::Probe(probe), cap))
        );
        assert!(
            sql.contains(", derived_other AS MATERIALIZED (SELECT 3 AS symbol LIMIT 1) ")
                && sql.contains("ELSE EXISTS (SELECT 1 FROM derived_other) END)"),
            "{sql}"
        );
    }

    /// The instances kept, and what they are (unit D1): cut by the cut mark
    /// or more symbols than the cap; in part by the in-part mark or more
    /// rows than the budget (two halves, each of which found every symbol);
    /// else whole.  Many rows of few symbols are whole.
    #[test]
    fn a_derive_says_what_is_missing() {
        let cap = SymbolCap::of_limit(ReadLimit::one_more_than(2));
        let row = |symbol, id| (symbol, id, 1, 1, 1, 1);
        let outcome = |rows: &[DerivedRow]| derived_ids(rows, cap, &[1], "t").unwrap().1;
        let many_rows: Vec<DerivedRow> = (1..=6).map(|id| row(7, id)).collect();
        let (ids, read) = derived_ids(&many_rows, cap, &[1], "t").unwrap();
        assert_eq!((ids.len(), read), (6, CapOutcome::Whole));
        let three: Vec<DerivedRow> = vec![row(7, 1), row(8, 2), row(9, 3)];
        assert_eq!(outcome(&three), CapOutcome::Cut);
        let cut = vec![row(7, 1), (0, 0, 0, 0, 0, 0)];
        let (ids, read) = derived_ids(&cut, cap, &[1], "t").unwrap();
        assert_eq!((ids.len(), read), (1, CapOutcome::Cut));
        let not_every_instance_read = vec![row(7, 1), (NOT_EVERY_INSTANCE_READ, 0, 0, 0, 0, 0)];
        let (ids, read) = derived_ids(&not_every_instance_read, cap, &[1], "t").unwrap();
        assert_eq!((ids.len(), read), (1, CapOutcome::InPart));
        let both = vec![
            row(7, 1),
            (NOT_EVERY_INSTANCE_READ, 0, 0, 0, 0, 0),
            (0, 0, 0, 0, 0, 0),
        ];
        assert_eq!(outcome(&both), CapOutcome::Cut, "the cut mark wins");
        let mut halves = three.clone();
        halves.push((NOT_EVERY_INSTANCE_READ, 0, 0, 0, 0, 0));
        assert_eq!(outcome(&halves), CapOutcome::Cut, "past the cap together");
        let past: Vec<DerivedRow> = (1..=21).map(|id| row(7, id)).collect();
        assert_eq!(outcome(&past), CapOutcome::InPart, "two whole halves");
        assert!(derived_ids(&[row(7, 1)], cap, &[2], "t").is_err(), "a leak");
    }
}
