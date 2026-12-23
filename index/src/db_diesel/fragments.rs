//! The SQL fragments the reads share, each written once.
//!
//! A FRAGMENT IS WRITTEN ONCE; A READ IS WRITTEN AS ITS OWN SQL.
//!
//! The reads of the index stay hand-built variants: they differ in
//! projection and in which side the planner may start from, and those
//! differences are measured (`+ 0`, `LATERAL … LIMIT 1`, the instance/symbol
//! pair).  What they repeat is three fragments, and each is rendered from
//! here, as [`super::attribution::belongs_to`] and
//! [`super::reference_test::passes`] are:
//!
//! - [`contains`]: one instance is inside another, by the numbering;
//! - [`has_body`]: an instance has a body, where a line selects its parent
//!   (carried by a compiled step's rows as [`BODY`], [`has_body_column`]);
//!   under `symbol`, [`EphSqlBuilder::symbol_has_body`]: its symbol has one
//!   ([`EphSqlBuilder::starts_line`] says which);
//! - [`enclosing_join`] and [`sits_in`]: the declaration a reference sits in,
//!   read from the reference or from the declaration;
//! - [`EphSqlBuilder::targets_symbols_of`]: a reference names one of the
//!   symbols of a set of instances.
//!
//! Every helper renders exactly the text its sites wrote out before it
//! existed: the aliases are arguments, and so is anything a site varied
//! (the `+ 0` hint, which column of the reference names its object).  The
//! SQL text is part of the SQL-cache key and of the plan; the golden files
//! (`askld/golden/sql.dict`) are the proof that it did not change.

use diesel::expression::SqlLiteral;
use diesel::prelude::*;
use diesel::sql_types::Bool;

use super::attribution::belongs_to;
use super::mixins::{EphSqlBuilder, EphVisibility, ParentDeclOn, Witness, PARENT_DECLS_ALIAS};
#[cfg(test)]
use super::relation::InstanceSet;
use super::relation::Targets;

/// SQL: the instance `inner` is inside the instance `outer`.
///
/// Both name a row with `dfs_enter` (and `outer` one with `dfs_exit`), in
/// the same object: that equality is the caller's join key and is not
/// repeated here.  The strict `<` on both sides excludes the instance
/// itself.  Ranges cannot answer this: what a macro generates shares one
/// extent, and only the numbering orders it.
pub(crate) fn contains(outer: &str, inner: &str) -> String {
    format!("{outer}.dfs_enter < {inner}.dfs_enter AND {inner}.dfs_enter < {outer}.dfs_exit")
}

/// SQL: the instance `instance` (a `symbol_instances` row) has a body: the
/// index records a content range for it (`DECISIONS.md` §4j).  An empty
/// range is a body; a prototype, an `extern`, a forward declaration, a
/// comment and a file nothing read have none.
///
/// A LINE SELECTS ITS PARENT ONLY WHEN WHAT THE PARENT STANDS FOR HAS A
/// BODY: unmarked, the instance at the line's parent end; under `symbol`,
/// the symbol ([`EphSqlBuilder::symbol_has_body`], unit BS), and then every
/// instance of it starts the line.  Every read where a line is the reason a
/// parent statement's row is kept (the line of a required child, and the
/// line through which an optional statement is found from its child) tests
/// this of the instance the line starts at, the place of the parent thing
/// that holds the child or that the reference sits in.  A line that LISTS
/// its child from a parent that is there already asks nothing of it, and
/// nor does the far end of any line.
///
/// A compiled core's steps carry it as a column, [`BODY`], read where the
/// row was fetched, so a test of a step's row reads the column, not the
/// table again.
pub(crate) fn has_body(instance: &str) -> String {
    format!("{instance}.content_range IS NOT NULL")
}

/// How many of a symbol's visible instances [`EphSqlBuilder::symbol_has_body`]
/// reads for a body, at most (unit BS).  The same bound as the notices'
/// look (`Index::bodies_of`, `LOOKED_FOR_A_BODY`): `init_module`, 9,714
/// declarations and no body, is decided "not known" after 64 rows (0.9 ms on
/// dev, warm), and a symbol that has a definition is decided at its first.
pub(crate) const SYMBOL_BODY_LOOKED: u64 = 64;

/// WHICH INSTANCES AT THE PARENT END OF A LINE A READ TAKES (unit BN): those
/// the line asks ([`has_body`]), as every statement's own read does, or
/// those it does not ask, as the notices of what was not asked read them
/// (`DECISIONS.md` §4j, "A partly asked answer says so").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bodies {
    /// The instances that have a body: the line asks them.
    With,
    /// The instances that have none: the line does not ask them.
    Without,
}

impl Bodies {
    /// SQL: the instance `instance`, at the parent end of a line whose parent
    /// statement says `symbol` when `by_symbol`, is one of these: it starts
    /// the line ([`EphSqlBuilder::starts_line`]: unmarked, it has a body),
    /// or it does not.
    pub(crate) fn of(
        self,
        instance: &str,
        by_symbol: bool,
        vis: &EphVisibility,
    ) -> super::mixins::EphSqlFragment<Bool> {
        let b = super::mixins::EphSqlFragment::<Bool>::builder();
        match self {
            Bodies::With => b.starts_line(instance, by_symbol, vis),
            Bodies::Without => b
                .sql("NOT (")
                .starts_line(instance, by_symbol, vis)
                .sql(")"),
        }
        .build()
    }
}

/// The column of a compiled step's row that says [`has_body`] of its
/// instance: written `{has_body} AS body` where the row is fetched, read as
/// `{row}.body` by a test of the row.
pub(crate) const BODY: &str = "body";

/// SQL: the row `row` of a step that carries [`BODY`] has a body.
pub(crate) fn has_body_column(row: &str) -> String {
    format!("{row}.{BODY}")
}

/// A reference row as a read names it: its alias, and the column that holds
/// the object it is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RefRow<'a> {
    alias: &'a str,
    object: &'static str,
}

impl<'a> RefRow<'a> {
    /// A `symbol_refs` row: its object is `from_object`.
    pub(crate) fn stored(alias: &'a str) -> Self {
        Self {
            alias,
            object: "from_object",
        }
    }

    /// A row of a relation that carries a reference's columns, its object
    /// projected as `object_id`.
    pub(crate) fn projected(alias: &'a str) -> Self {
        Self {
            alias,
            object: "object_id",
        }
    }
}

/// SQL: join `owner_table` as `owner`, the declarations the reference
/// `reference` sits in -- a read of the declarations around references in
/// hand.
///
/// `JOIN {owner_table} {owner} ON {owner}.object_id = {reference's object}
/// AND` [`belongs_to`].  The key is written declaration first, the side this
/// join reads.
pub(crate) fn enclosing_join(reference: RefRow<'_>, owner_table: &str, owner: &str) -> String {
    format!(
        "JOIN {owner_table} {owner} ON {owner}.object_id = {alias}.{object} AND {inside}",
        alias = reference.alias,
        object = reference.object,
        inside = belongs_to(reference.alias, owner)
    )
}

/// [`enclosing_join`] where Diesel builds the join: `parent_decls`, the
/// declarations a `symbol_refs` row sits in, as the two family reads join
/// them.  The key is the join's `ON`; the test is
/// [`parent_decls_hold_the_reference`], a filter, which Diesel renders in
/// `WHERE`, where those reads have it.
pub(crate) fn parent_decls_on() -> ParentDeclOn {
    use crate::schema_diesel::{symbol_instances, symbol_refs};
    PARENT_DECLS_ALIAS
        .field(symbol_instances::dsl::object_id)
        .eq(symbol_refs::dsl::from_object)
}

/// The test of [`parent_decls_on`]: the `symbol_refs` row belongs to
/// `parent_decls` ([`belongs_to`]).
pub(crate) fn parent_decls_hold_the_reference() -> SqlLiteral<Bool> {
    diesel::dsl::sql::<Bool>(&belongs_to("symbol_refs", "parent_decls"))
}

/// SQL: the reference `reference` (a `symbol_refs` row) sits in the
/// declaration `owner` -- a read of the references inside declarations in
/// hand.
///
/// `{reference}.from_object = {owner}.object_id AND` [`belongs_to`].  The
/// key is written reference first, the side this condition reads.
pub(crate) fn sits_in(reference: &str, owner: &str) -> String {
    format!(
        "{reference}.from_object = {owner}.object_id AND {}",
        belongs_to(reference, owner)
    )
}

/// Where the planner may start a read of "references to the symbols of S".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hint {
    /// Plainly: the target is an index condition, and a plan may start from
    /// it (scope instance -> its symbol -> every reference to it).
    Index,
    /// `+ 0`: the target is a filter and nothing else, so the plan starts
    /// from the other side.  Measured where it is used (`children_in_scope`).
    FilterOnly,
}

impl<ST> EphSqlBuilder<ST> {
    /// SQL: THE SYMBOL `symbol` (a column or a value) HAS A BODY: one of its
    /// instances in the layers the read sees has one ([`has_body`];
    /// `DECISIONS.md` §4j, "Under `symbol` the symbol is asked as a whole",
    /// unit BS).  Under `symbol` a statement stands for its symbol, and a
    /// line selects its parent when the symbol has a body: then every
    /// instance of it starts the line ([`Self::starts_line`]).
    ///
    /// Bounded: the first [`SYMBOL_BODY_LOOKED`] visible instances, in the
    /// order of `symbol_instances (symbol, instance_type, layer)`, so that a
    /// definition (type 1, the instance that has a body where any has) is
    /// read first and the probe stops at it (an order, not a test: the test
    /// is the content range).  A symbol none of whose first instances has a
    /// body is taken to have none, though a later one might: the line is
    /// then not asked, the direction that keeps every answer true (what is
    /// not asked is not kept; nothing is kept that should not be).
    pub(crate) fn symbol_has_body(self, symbol: &str, vis: &EphVisibility) -> Self {
        self.sql(format!(
            "EXISTS (SELECT 1 FROM (SELECT sb.content_range FROM index.symbol_instances sb \
             WHERE sb.symbol = {symbol} AND "
        ))
        .eph_visibility("sb.layer", vis)
        .sql(format!(
            " ORDER BY sb.instance_type LIMIT {SYMBOL_BODY_LOOKED}) sb WHERE {})",
            has_body("sb")
        ))
    }

    /// SQL: THE INSTANCE `instance` STARTS A LINE THAT SELECTS ITS PARENT
    /// (`DECISIONS.md` §4j): it has a body ([`has_body`]), or, when its
    /// statement says `symbol` (`by_symbol`), its symbol has one
    /// ([`Self::symbol_has_body`], asked only of an instance without one).
    pub(crate) fn starts_line(self, instance: &str, by_symbol: bool, vis: &EphVisibility) -> Self {
        if by_symbol {
            self.sql(format!("({} OR ", has_body(instance)))
                .symbol_has_body(&format!("{instance}.symbol"), vis)
                .sql(")")
        } else {
            self.sql(has_body(instance))
        }
    }

    /// SQL: the reference `reference` names one of the symbols of `targets`,
    /// read as `instance` under `vis` where they are instances.
    ///
    /// Held symbols ([`Targets::Symbols`]) are bound as values:
    /// `{reference}.to_symbol[ + 0] = ANY($symbols)`.  The planner looks a
    /// value up in the column's statistics; a subquery's result it guesses
    /// at rows / n_distinct, about 400 references for `kfree`, which has
    /// 36,755 on the kernel index, and the parents read of `kfree` from the
    /// 829 declarations of `bt-bmc.c` started from `kfree` (140 ms for no
    /// row, 2 ms bound).
    ///
    /// Instances whose symbols the caller does not hold
    /// ([`Targets::Instances`]) are read here: `{reference}.to_symbol[ + 0]
    /// IN (SELECT {instance}.symbol FROM index.symbol_instances {instance}
    /// WHERE <layers> AND <in set>)`.  A semi-join, not a join: a symbol
    /// with sixty instances is still one thing referred to.  Where a read
    /// keeps this form it was measured to plan better than the bound one
    /// (the typed derive of parents, the probe's role and walk: see
    /// `sql/references_to.rs`).
    ///
    /// Either way the instances are a member of the read's partition
    /// ([`EphVisibility::witness`]): an ephemeral instance of a persistent
    /// symbol (`layer { ephemeral_instance(symbol_id=…) }`) makes every
    /// reference to that symbol a row of the read, persistent as those
    /// references are, and only the instance says the row is the ephemeral
    /// half's.  So held symbols are filtered by the layer of the instance
    /// each came from, as `{instance}.layer = ANY(…)` filters the rows: the
    /// symbols of the instances in the member's layers; as an arm's driver
    /// those of the instances on the chain that no root instance of the set
    /// gives ([`super::relation::SymbolsOf::only_chain`]; the subquery form says `AND … NOT
    /// IN`): those are the persistent half's.  The hint is the read's, for
    /// the walk it starts elsewhere; an arm driven by these instances starts
    /// from them, so there they are an index condition (no `+ 0`).
    pub(crate) fn targets_symbols_of(
        self,
        reference: &str,
        instance: &str,
        targets: Targets<'_>,
        vis: &EphVisibility,
        hint: Hint,
    ) -> Self {
        let hint = match hint {
            Hint::Index => "",
            Hint::FilterOnly => " + 0",
        };
        match targets {
            Targets::Symbols(held) => {
                // The arm starts from the chain's instances, so their symbols
                // are an index condition whatever the read's hint (see below).
                let (hint, symbols) = match vis.witness() {
                    Witness::Within(layers) => (hint, held.within(&layers)),
                    Witness::OnlyChain { chain, roots } => ("", held.only_chain(&chain, &roots)),
                };
                self.sql(format!("{reference}.to_symbol{hint} = ANY("))
                    .bind_symbols(symbols)
                    .sql(")")
            }
            Targets::Instances(set) => {
                let symbols_of = |builder: Self, layers: Vec<i64>| {
                    builder
                        .sql(format!(
                            "(SELECT {instance}.symbol FROM index.symbol_instances {instance} WHERE "
                        ))
                        .layer_in(&format!("{instance}.layer"), layers)
                        .sql(" AND ")
                        .in_set(&format!("{instance}.id"), set)
                        .sql(")")
                };
                match vis.witness() {
                    Witness::Within(layers) => {
                        symbols_of(self.sql(format!("{reference}.to_symbol{hint} IN ")), layers)
                    }
                    // The arm starts from the chain's instances, so their
                    // symbols are an index condition whatever the read's
                    // hint: with `+ 0` the arm had no way in but a scan of
                    // every reference, costed so high that Postgres compiled
                    // it (JIT, 733 ms of a 755 ms read whose rows took 24 ms;
                    // `{ "device" }` under a chain).
                    Witness::OnlyChain { chain, roots } => {
                        let on_chain =
                            symbols_of(self.sql(format!("({reference}.to_symbol IN ")), chain);
                        symbols_of(
                            on_chain.sql(format!(" AND {reference}.to_symbol NOT IN ")),
                            roots,
                        )
                        .sql(")")
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_diesel::mixins::EphSqlFragment;
    use crate::db_diesel::selection::{EphContext, RootLayer};
    use crate::symbols::SymbolInstanceId;

    #[test]
    fn contains_is_the_strict_interval_of_the_outer_instance() {
        assert_eq!(
            contains("container_instances", "symbol_instances"),
            "container_instances.dfs_enter < symbol_instances.dfs_enter \
             AND symbol_instances.dfs_enter < container_instances.dfs_exit"
        );
    }

    #[test]
    fn a_reference_belongs_to_what_contains_it() {
        assert!(belongs_to("sr", "pd").starts_with(&contains("pd", "sr")));
    }

    #[test]
    fn the_enclosing_join_reads_the_declaration_first() {
        assert_eq!(
            enclosing_join(RefRow::stored("sr"), "index.symbol_instances", "pd"),
            format!(
                "JOIN index.symbol_instances pd ON pd.object_id = sr.from_object AND {}",
                belongs_to("sr", "pd")
            )
        );
        assert_eq!(
            enclosing_join(RefRow::projected("pt"), "index.symbol_instances", "pd"),
            format!(
                "JOIN index.symbol_instances pd ON pd.object_id = pt.object_id AND {}",
                belongs_to("pt", "pd")
            )
        );
    }

    #[test]
    fn sitting_in_reads_the_reference_first() {
        assert_eq!(
            sits_in("sr", "from_inst"),
            format!(
                "sr.from_object = from_inst.object_id AND {}",
                belongs_to("sr", "from_inst")
            )
        );
    }

    /// UNDER `symbol` A LINE STARTS WHERE THE SYMBOL HAS A BODY (unit BS):
    /// unmarked, the instance's own content range; marked, that or a probe
    /// of the symbol's first visible instances in the order of the index
    /// on `(symbol, instance_type, layer)`, bounded, with its layers.
    #[test]
    fn a_marked_line_starts_where_the_symbol_has_a_body() {
        let eph = EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 7,
            name: "p".to_string(),
            hash: vec![0; 32],
        }]);
        let vis = EphVisibility::combined(&eph);
        let render = |by_symbol: bool| {
            let fragment = EphSqlFragment::<diesel::sql_types::Bool>::builder()
                .starts_line("pd", by_symbol, &vis)
                .build();
            diesel::debug_query::<diesel::pg::Pg, _>(&fragment).to_string()
        };
        assert_eq!(render(false), "pd.content_range IS NOT NULL -- binds: []");
        assert_eq!(
            render(true),
            format!(
                "(pd.content_range IS NOT NULL OR EXISTS (SELECT 1 FROM (SELECT sb.content_range \
                 FROM index.symbol_instances sb WHERE sb.symbol = pd.symbol AND \
                 sb.layer = ANY($1) ORDER BY sb.instance_type LIMIT {SYMBOL_BODY_LOOKED}) sb \
                 WHERE sb.content_range IS NOT NULL)) -- binds: [[7]]"
            )
        );
    }

    #[test]
    fn targets_symbols_of_renders_the_semi_join_and_its_hint() {
        let eph = EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 7,
            name: "p".to_string(),
            hash: vec![0; 32],
        }]);
        let vis = EphVisibility::combined(&eph);
        let render = |hint: Hint| {
            let fragment = EphSqlFragment::<diesel::sql_types::Bool>::builder()
                .targets_symbols_of(
                    "sr",
                    "si",
                    (&InstanceSet::Ids(SymbolInstanceId::all([3, 4]))).into(),
                    &vis,
                    hint,
                )
                .build();
            diesel::debug_query::<diesel::pg::Pg, _>(&fragment).to_string()
        };
        assert_eq!(
            render(Hint::Index),
            "sr.to_symbol IN (SELECT si.symbol FROM index.symbol_instances si \
             WHERE si.layer = ANY($1) AND si.id = ANY($2)) -- binds: [[7], [3, 4]]"
        );
        assert_eq!(
            render(Hint::FilterOnly),
            "sr.to_symbol + 0 IN (SELECT si.symbol FROM index.symbol_instances si \
             WHERE si.layer = ANY($1) AND si.id = ANY($2)) -- binds: [[7], [3, 4]]"
        );
    }

    /// Held symbols are bound as values: in a member's layers, by the layer
    /// of the instance each came from; as an arm's driver, those of the
    /// chain's instances that no root instance gives, as an index condition
    /// whatever the hint.  Sorted, each once.
    #[test]
    fn targets_symbols_of_binds_held_symbols_as_values() {
        use super::super::relation::SymbolsOf;
        use crate::symbols::SymbolId;
        let mut eph = EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 7,
            name: "p".to_string(),
            hash: vec![0; 32],
        }]);
        eph.push_materialisation(&[(7, -3)]);
        let held = SymbolsOf::from_pairs([
            (-3, SymbolId::new(40)),
            (7, SymbolId::new(30)),
            (-3, SymbolId::new(30)),
        ]);
        let render = |vis: &EphVisibility, hint: Hint| {
            let fragment = EphSqlFragment::<diesel::sql_types::Bool>::builder()
                .targets_symbols_of("sr", "si", (&held).into(), vis, hint)
                .build();
            diesel::debug_query::<diesel::pg::Pg, _>(&fragment).to_string()
        };
        let combined = EphVisibility::combined(&eph);
        assert_eq!(
            render(&combined, Hint::Index),
            "sr.to_symbol = ANY($1) -- binds: [[30, 40]]"
        );
        assert_eq!(
            render(&EphVisibility::combined(&eph), Hint::FilterOnly),
            "sr.to_symbol + 0 = ANY($1) -- binds: [[30, 40]]"
        );
        assert_eq!(
            render(&EphVisibility::root_only(&eph), Hint::FilterOnly),
            "sr.to_symbol + 0 = ANY($1) -- binds: [[30]]"
        );
        assert_eq!(
            render(&EphVisibility::arm(&eph, 0), Hint::FilterOnly),
            "sr.to_symbol = ANY($1) -- binds: [[40]]"
        );
        assert_eq!(
            render(&EphVisibility::arm(&eph, 1), Hint::Index),
            "sr.to_symbol = ANY($1) -- binds: [[30]]"
        );
    }

    /// As the driver of an ephemeral arm the instances are on the chain, and
    /// a symbol a root instance of the set gives is left to the persistent
    /// half; as any other member of an arm, they are at the roots (before
    /// the driver) or anywhere visible (after it).
    #[test]
    fn targets_symbols_of_drives_an_arm_from_the_chain_alone() {
        let mut eph = EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 7,
            name: "p".to_string(),
            hash: vec![0; 32],
        }]);
        eph.push_materialisation(&[(7, -3)]);
        let render_as = |vis: &EphVisibility, hint: Hint| {
            let fragment = EphSqlFragment::<diesel::sql_types::Bool>::builder()
                .targets_symbols_of(
                    "sr",
                    "si",
                    (&InstanceSet::Ids(SymbolInstanceId::all([3, -4]))).into(),
                    vis,
                    hint,
                )
                .build();
            diesel::debug_query::<diesel::pg::Pg, _>(&fragment).to_string()
        };
        let render = |vis: &EphVisibility| render_as(vis, Hint::Index);
        // The driver starts from the instances, whatever the read's hint.
        assert_eq!(
            render_as(&EphVisibility::arm(&eph, 0), Hint::FilterOnly),
            render(&EphVisibility::arm(&eph, 0))
        );
        assert!(render_as(&EphVisibility::combined(&eph), Hint::FilterOnly).contains(" + 0 IN "));
        assert_eq!(
            render(&EphVisibility::arm(&eph, 0)),
            "(sr.to_symbol IN (SELECT si.symbol FROM index.symbol_instances si \
             WHERE si.layer = ANY($1) AND si.id = ANY($2)) \
             AND sr.to_symbol NOT IN (SELECT si.symbol FROM index.symbol_instances si \
             WHERE si.layer = ANY($3) AND si.id = ANY($4))) \
             -- binds: [[-3], [3, -4], [7], [3, -4]]"
        );
        let before_its_driver = EphVisibility::arm(&eph, 1);
        assert!(render(&before_its_driver).ends_with("-- binds: [[7], [3, -4]]"));
        let after_the_driver = EphVisibility::arm(&eph, 0);
        let _ = after_the_driver.pred("x.layer");
        assert!(render(&after_the_driver).ends_with("-- binds: [[7, -3], [3, -4]]"));
        assert!(render(&EphVisibility::root_only(&eph)).ends_with("-- binds: [[7], [3, -4]]"));
        assert!(render(&EphVisibility::combined(&eph)).ends_with("-- binds: [[7, -3], [3, -4]]"));
    }
}
