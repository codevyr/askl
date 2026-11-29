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
use super::mixins::{EphSqlBuilder, EphVisibility, ParentDeclOn, PARENT_DECLS_ALIAS};
use super::relation::InstanceSet;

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
    /// SQL: the reference `reference` names a symbol one of the instances of
    /// `set` is an instance of, those instances read as `instance` under
    /// `vis`.
    ///
    /// `{reference}.to_symbol[ + 0] IN (SELECT {instance}.symbol FROM
    /// index.symbol_instances {instance} WHERE <visible> AND <in set>)`.  A
    /// semi-join, not a join: a symbol with sixty instances is still one
    /// thing referred to.
    pub(crate) fn targets_symbols_of(
        self,
        reference: &str,
        instance: &str,
        set: &InstanceSet,
        vis: &EphVisibility,
        hint: Hint,
    ) -> Self {
        let hint = match hint {
            Hint::Index => "",
            Hint::FilterOnly => " + 0",
        };
        self.sql(format!(
            "{reference}.to_symbol{hint} IN \
             (SELECT {instance}.symbol FROM index.symbol_instances {instance} WHERE "
        ))
        .eph_visibility(&format!("{instance}.layer"), vis)
        .sql(" AND ")
        .in_set(&format!("{instance}.id"), set)
        .sql(")")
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
                    &InstanceSet::Ids(SymbolInstanceId::all([3, 4])),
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
}
