use std::marker::PhantomData;

use diesel::dsl::Eq;
use diesel::expression::{is_aggregate, BoxableExpression, ValidGrouping};
use diesel::helper_types::{AsSelect, InnerJoinQuerySource};
use diesel::internal::table_macro::{BoxedSelectStatement, FromClause};
use diesel::pg::Pg;
use diesel::prelude::*;
use diesel::query_builder::{AstPass, QueryFragment, QueryId};
use diesel::query_source::{Alias, AliasedField};
use diesel::sql_types::{BigInt, Bool, Int4range, Integer, Nullable, Text};
use sha2::{Digest, Sha256};

use crate::db_diesel::selection::EphContext;
use crate::ltree::Ltree;
use crate::models_diesel::{Object, Project, Symbol, SymbolInstance, SymbolRef};
use crate::schema_diesel as index_schema;
use crate::symbols::{
    build_lquery_and_tokens, is_leaf_char, normalize_leaf_fragment, normalize_symbol_tokens,
    smart_case_sensitive, symbol_name_to_path, SymbolId, SymbolInstanceId,
};

diesel::alias! {
    pub const PARENT_SYMBOLS_ALIAS: Alias<ParentSymbolsAlias> =
        index_schema::symbols as parent_symbols;
    pub const PARENT_DECLS_ALIAS: Alias<ParentDeclsAlias> =
        index_schema::symbol_instances as parent_decls;
    // Aliases for containment queries
    pub const CONTAINER_INSTANCE_ALIAS: Alias<ContainerInstanceAlias> =
        index_schema::symbol_instances as container_instances;
    pub const CONTAINER_SYMBOL_ALIAS: Alias<ContainerSymbolAlias> =
        index_schema::symbols as container_symbols;
    pub const CONTAINER_TYPE_ALIAS: Alias<ContainerTypeAlias> =
        index_schema::symbol_types as container_types;
    pub const CONTAINED_INSTANCE_ALIAS: Alias<ContainedInstanceAlias> =
        index_schema::symbol_instances as contained_instances;
    pub const CONTAINED_SYMBOL_ALIAS: Alias<ContainedSymbolAlias> =
        index_schema::symbols as contained_symbols;
    pub const CONTAINED_TYPE_ALIAS: Alias<ContainedTypeAlias> =
        index_schema::symbol_types as contained_types;
}

type SymbolInstanceJoinSource = InnerJoinQuerySource<
    index_schema::symbols::table,
    index_schema::symbol_instances::table,
    Eq<index_schema::symbols::columns::id, index_schema::symbol_instances::columns::symbol>,
>;

type SymbolInstanceProjectJoinSource = InnerJoinQuerySource<
    SymbolInstanceJoinSource,
    index_schema::projects::table,
    Eq<index_schema::symbols::columns::project_id, index_schema::projects::columns::id>,
>;

type SymbolInstanceProjectObjectJoin = InnerJoinQuerySource<
    SymbolInstanceProjectJoinSource,
    index_schema::objects::table,
    Eq<index_schema::objects::columns::id, index_schema::symbol_instances::columns::object_id>,
>;

type SelectionTuple = (
    AsSelect<Symbol, Pg>,
    AsSelect<SymbolInstance, Pg>,
    AsSelect<Object, Pg>,
    AsSelect<Project, Pg>,
);

pub type CurrentQuery<'a> =
    BoxedSelectStatement<'a, SelectionTuple, FromClause<SymbolInstanceProjectObjectJoin>, Pg>;

/// Same join tree as [`CurrentQuery`], projected to `symbol_instances.id`
/// only — the probe shape: capped probes fetch up to cap+1 ids, so the
/// payload must stay bytes-cheap regardless of how wide the predicate is.
pub type CurrentIdQuery<'a> =
    BoxedSelectStatement<'a, BigInt, FromClause<SymbolInstanceProjectObjectJoin>, Pg>;

type SymbolInstanceColumnsSqlType = (
    BigInt,
    BigInt,
    Integer,
    Int4range,
    Integer,
    BigInt,
    Integer,
    BigInt,
    BigInt,
    Nullable<Int4range>,
    Nullable<Int4range>,
    Nullable<Int4range>,
); // (id, symbol, object_id, offset_range, instance_type, layer,
   //  nesting_level, dfs_enter, dfs_exit, name_range, signature_range,
   //  content_range)

type SymbolColumnsSqlType = (
    BigInt,
    Text,
    Ltree,
    Integer,
    Integer,
    Nullable<Integer>,
    Text,
    BigInt,
    Bool,
); // (id, name, symbol_path, project_id, symbol_type, symbol_scope, leaf_name, layer, folded)

/// The parents query returns one row per *(reference site, enclosing
/// declaration)* and nothing about the referenced symbol beyond
/// `symbol_refs.to_symbol`.
///
/// It used to carry the target `Symbol` and `SymbolInstance` too, which forced
/// a join to every instance of the referenced symbol — the row count was
/// multiplied by that instance count for information the caller already holds.
/// `find_symbol` reconstructs the target side from `current`, whose instances
/// ARE the query's `source_ids`.
type ParentSelectionTuple = (
    AsSelect<SymbolRef, Pg>,
    SymbolInstanceColumnsSqlType, // We cannot use AsSelect<SymbolInstance, Pg> here due to ambiguity
);

type SymbolRefSymbolJoin = InnerJoinQuerySource<
    index_schema::symbol_refs::table,
    index_schema::symbols::table,
    Eq<index_schema::symbol_refs::columns::to_symbol, index_schema::symbols::columns::id>,
>;

pub(crate) type ParentDeclOn = Eq<
    AliasedField<ParentDeclsAlias, index_schema::symbol_instances::columns::object_id>,
    index_schema::symbol_refs::columns::from_object,
>;

pub type ParentsQuery<'a> =
    BoxedSelectStatement<'a, ParentSelectionTuple, FromClause<ParentsJoinSource>, Pg>;

/// The children query returns one row per *(reference site, enclosing
/// declaration)*, with the symbol the reference names and nothing about that
/// symbol's instances.
///
/// It used to carry the target `SymbolInstance` too, which joined every
/// reference to every instance of the symbol it names: a row count multiplied
/// by that instance count, under a limit that counted the rows.  A reference
/// names a symbol, not one of its instances, so which instance it ends on is
/// chosen after the read (`Index::reference_targets`), once per symbol.  The
/// mirror of [`ParentSelectionTuple`].
type ChildSelectionTuple = (
    SymbolColumnsSqlType,         // the enclosing declaration's symbol
    AsSelect<Symbol, Pg>,         // the symbol referred to
    SymbolInstanceColumnsSqlType, // the enclosing declaration
    AsSelect<SymbolRef, Pg>,
    AsSelect<Object, Pg>,
);

type ParentSymbolOn = Eq<
    AliasedField<ParentSymbolsAlias, index_schema::symbols::columns::id>,
    AliasedField<ParentDeclsAlias, index_schema::symbol_instances::columns::symbol>,
>;

type ParentObjectOn = Eq<
    index_schema::objects::columns::id,
    AliasedField<ParentDeclsAlias, index_schema::symbol_instances::columns::object_id>,
>;

type SymbolRefSymbolParentInstanceJoin =
    InnerJoinQuerySource<SymbolRefSymbolJoin, Alias<ParentDeclsAlias>, ParentDeclOn>;

type SymbolRefSymbolParentInstanceParentSymbolJoin = InnerJoinQuerySource<
    SymbolRefSymbolParentInstanceJoin,
    Alias<ParentSymbolsAlias>,
    ParentSymbolOn,
>;

/// `symbol_refs ⋈ parent_decls ⋈ parent_symbols` — the parents query's FROM
/// clause.  The referenced symbol's own rows are deliberately absent: joining
/// them fanned every reference out across all instances of that symbol (see
/// [`ParentSelectionTuple`]).  `parent_symbols` stays because the enclosing
/// declaration's symbol must pass the ephemeral-visibility predicate.
type SymbolRefParentInstanceJoin =
    InnerJoinQuerySource<index_schema::symbol_refs::table, Alias<ParentDeclsAlias>, ParentDeclOn>;

type ParentsJoinSource =
    InnerJoinQuerySource<SymbolRefParentInstanceJoin, Alias<ParentSymbolsAlias>, ParentSymbolOn>;

/// `symbol_refs ⋈ symbols ⋈ parent_decls ⋈ parent_symbols ⋈ objects` — the
/// children query's FROM clause.  `symbols` is the symbol referred to; its
/// instances are deliberately absent (see [`ChildSelectionTuple`]), so a
/// children filter can speak of the reference, of what encloses it and of the
/// symbol it names, and of nothing else.
type ChildrenJoinSource = InnerJoinQuerySource<
    SymbolRefSymbolParentInstanceParentSymbolJoin,
    index_schema::objects::table,
    ParentObjectOn,
>;

pub type ChildrenQuery<'a> =
    BoxedSelectStatement<'a, ChildSelectionTuple, FromClause<ChildrenJoinSource>, Pg>;

// ============================================================================
// Containment query types (has_parents, has_children)
// ============================================================================

// has_parents: find containers of current symbols
// Query structure: symbol_instances -> symbols -> symbol_types -> container_instances -> container_symbols -> container_types
type HasParentsSelectionTuple = (
    AsSelect<Symbol, Pg>,         // child_symbol (current)
    AsSelect<SymbolInstance, Pg>, // child_instance (current)
    SymbolColumnsSqlType,         // parent_symbol (container)
    SymbolInstanceColumnsSqlType, // parent_instance (container)
);

// Join type for symbol_instances -> symbols
type InstanceSymbolJoin = InnerJoinQuerySource<
    index_schema::symbol_instances::table,
    index_schema::symbols::table,
    Eq<index_schema::symbol_instances::columns::symbol, index_schema::symbols::columns::id>,
>;

// Join type for symbol_instances -> symbols -> symbol_types
type InstanceSymbolTypeJoin = InnerJoinQuerySource<
    InstanceSymbolJoin,
    index_schema::symbol_types::table,
    Eq<index_schema::symbols::columns::symbol_type, index_schema::symbol_types::columns::id>,
>;

// Join type for ... -> container_instances
type ContainerInstanceOn = Eq<
    AliasedField<ContainerInstanceAlias, index_schema::symbol_instances::columns::object_id>,
    index_schema::symbol_instances::columns::object_id,
>;

type InstanceSymbolTypeContainerInstanceJoin = InnerJoinQuerySource<
    InstanceSymbolTypeJoin,
    Alias<ContainerInstanceAlias>,
    ContainerInstanceOn,
>;

// Join type for ... -> container_symbols
type ContainerSymbolOn = Eq<
    AliasedField<ContainerSymbolAlias, index_schema::symbols::columns::id>,
    AliasedField<ContainerInstanceAlias, index_schema::symbol_instances::columns::symbol>,
>;

type InstanceSymbolTypeContainerInstanceSymbolJoin = InnerJoinQuerySource<
    InstanceSymbolTypeContainerInstanceJoin,
    Alias<ContainerSymbolAlias>,
    ContainerSymbolOn,
>;

// Join type for ... -> container_types
type ContainerTypeOn = Eq<
    AliasedField<ContainerTypeAlias, index_schema::symbol_types::columns::id>,
    AliasedField<ContainerSymbolAlias, index_schema::symbols::columns::symbol_type>,
>;

type HasParentsJoinSource = InnerJoinQuerySource<
    InstanceSymbolTypeContainerInstanceSymbolJoin,
    Alias<ContainerTypeAlias>,
    ContainerTypeOn,
>;

/// The row of a read of containers (`sql/containment.rs`, `containers_of`):
/// the given instance's symbol and row, the container's symbol and row.
pub(crate) type HasParentsRowSqlType = HasParentsSelectionTuple;

// has_children: find symbols contained by current symbols
// Query structure: symbol_instances -> symbols -> symbol_types -> objects -> contained_instances -> contained_symbols -> contained_types
type HasChildrenSelectionTuple = (
    AsSelect<Symbol, Pg>,         // parent_symbol (current)
    AsSelect<SymbolInstance, Pg>, // parent_instance (current)
    SymbolColumnsSqlType,         // child_symbol (contained)
    SymbolInstanceColumnsSqlType, // child_instance (contained)
    AsSelect<Object, Pg>,         // parent_object
);

// Join type for ... -> objects
type InstanceSymbolTypeObjectJoin = InnerJoinQuerySource<
    InstanceSymbolTypeJoin,
    index_schema::objects::table,
    Eq<index_schema::objects::columns::id, index_schema::symbol_instances::columns::object_id>,
>;

// Join type for ... -> contained_instances
type ContainedInstanceOn = Eq<
    AliasedField<ContainedInstanceAlias, index_schema::symbol_instances::columns::object_id>,
    index_schema::symbol_instances::columns::object_id,
>;

type InstanceSymbolTypeObjectContainedInstanceJoin = InnerJoinQuerySource<
    InstanceSymbolTypeObjectJoin,
    Alias<ContainedInstanceAlias>,
    ContainedInstanceOn,
>;

// Join type for ... -> contained_symbols
type ContainedSymbolOn = Eq<
    AliasedField<ContainedSymbolAlias, index_schema::symbols::columns::id>,
    AliasedField<ContainedInstanceAlias, index_schema::symbol_instances::columns::symbol>,
>;

type InstanceSymbolTypeObjectContainedInstanceSymbolJoin = InnerJoinQuerySource<
    InstanceSymbolTypeObjectContainedInstanceJoin,
    Alias<ContainedSymbolAlias>,
    ContainedSymbolOn,
>;

// Join type for ... -> contained_types
type ContainedTypeOn = Eq<
    AliasedField<ContainedTypeAlias, index_schema::symbol_types::columns::id>,
    AliasedField<ContainedSymbolAlias, index_schema::symbols::columns::symbol_type>,
>;

type HasChildrenJoinSource = InnerJoinQuerySource<
    InstanceSymbolTypeObjectContainedInstanceSymbolJoin,
    Alias<ContainedTypeAlias>,
    ContainedTypeOn,
>;

pub type HasChildrenQuery<'a> =
    BoxedSelectStatement<'a, HasChildrenSelectionTuple, FromClause<HasChildrenJoinSource>, Pg>;

/// An lquery predicate against `column`.
///
/// The column is wrapped in `::text::ltree` **on purpose**, to keep this
/// predicate away from `symbols_project_path_gist_idx`.  This is not
/// cosmetic and it is not redundant.
///
/// Every lquery this module builds begins with `*`, which GiST-ltree cannot
/// prune: matching one costs a full walk of the 1.5 GB index -- 79,456 pages
/// to return a single row, 0.39 s warm and 19.6 s cold for the same plan.
/// Worse, GiST-ltree has no selectivity estimator; it reports a constant
/// `rows=591` whatever the pattern, so against that fixed estimate a second
/// bitmap always looks cheap and the planner `BitmapAnd`s the walk back in
/// even when a far better access path exists.  Measured: adding the token
/// pre-filter beside this predicate changed nothing at all until the cast
/// went in.
///
/// A predicate the planner cannot cost must not be offered as an access path.
/// The cast stops the expression matching the indexed column, leaving the
/// lquery as the recheck it should be over candidates from
/// `symbols_path_tokens_gin` (see [`path_tokens_contains_sql`]).  Deleting it
/// silently restores the full walk.
fn ltree_filter_sql(column: &str, lquery: &str) -> String {
    format!("({column}::text)::ltree ~ '{lquery}'::lquery")
}

/// Token-set pre-filter for a compound name: the labels the lquery requires,
/// as a containment test `symbols_path_tokens_gin` can answer.
///
/// Sound because an ordered-subset match on labels `a..b` implies the set
/// containment `{a,b} subset labels(path)`.  It is only ever a pre-filter --
/// the lquery beside it still decides, since containment knows nothing about
/// order or repetition.
///
/// The pre-filter is over `symbol_path` and deliberately not over `name`: the
/// labels are not substrings of `name`.  `index.symbol_name_to_ltree` strips
/// `* [ ] { } , @ - ( )` and space, then drops anything outside `[A-Za-z0-9_]`
/// per label, so `foo-bar.baz` is stored as `foobar.baz` -- 4.6% of names on
/// the reference deployment contain such characters, and a `name`-based
/// pre-filter would silently drop every one of them.
///
/// Tokens are interpolated rather than bound; the `[A-Za-z0-9_]+` invariant
/// asserted in [`CompoundNameMixin::with_options`] is what makes that safe.
fn path_tokens_contains_sql(column: &str, tokens: &[String]) -> String {
    let list = tokens
        .iter()
        .map(|t| format!("'{t}'"))
        .collect::<Vec<_>>()
        .join(",");
    format!("string_to_array({column}::text, '.') @> ARRAY[{list}]::text[]")
}

// ============================================================================
// OwnedSql — an owned raw SQL expression for use in boxed trait objects
// ============================================================================

/// Owned SQL literal expression. Unlike `diesel::dsl::sql()` which borrows,
/// this owns its string and can be boxed as `'static` trait object.
/// Used for raw SQL predicates (ltree queries, NOT EXISTS subqueries).
#[derive(Debug, Clone)]
pub(crate) struct OwnedSql<ST> {
    sql: String,
    _marker: PhantomData<ST>,
}

impl<ST> OwnedSql<ST> {
    pub(crate) fn new(sql: String) -> Self {
        Self {
            sql,
            _marker: PhantomData,
        }
    }
}

impl<ST: 'static + Send + diesel::sql_types::SingleValue> Expression for OwnedSql<ST> {
    type SqlType = ST;
}

impl<ST: 'static + Send> QueryFragment<Pg> for OwnedSql<ST> {
    fn walk_ast<'b>(&'b self, mut pass: AstPass<'_, 'b, Pg>) -> diesel::QueryResult<()> {
        pass.push_sql(&self.sql);
        Ok(())
    }
}

impl<ST: 'static + Send + diesel::sql_types::SingleValue, QS> SelectableExpression<QS>
    for OwnedSql<ST>
{
}
impl<ST: 'static + Send + diesel::sql_types::SingleValue, QS> AppearsOnTable<QS> for OwnedSql<ST> {}

impl<ST> QueryId for OwnedSql<ST> {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl<ST: 'static + Send + diesel::sql_types::SingleValue, GB> ValidGrouping<GB> for OwnedSql<ST> {
    type IsAggregate = is_aggregate::No;
}

// ============================================================================
// EphSqlFragment — composable SQL pieces interleaved with i64 array binds
// ============================================================================

/// One piece of an [`EphSqlFragment`].  The fragment serialises by emitting
/// each part in order: `Sql` text is pushed as-is, each bind is sent as a
/// single `Array<BigInt>` bind parameter — Diesel assigns positional `$N`
/// placeholders.
#[derive(Debug, Clone)]
enum EphSqlPart {
    Sql(String),
    /// The visible layers.
    BindLayerIds(Vec<i64>),
    /// Instances, bound as the integers they are (see [`RowId`]).
    ///
    /// [`RowId`]: crate::symbols::RowId
    BindInstanceIds(Vec<SymbolInstanceId>),
    /// Symbols, bound as the integers they are.
    BindSymbolIds(Vec<SymbolId>),
    /// An instance type, bound as the integer it is: a type constant is a
    /// parameter, never a number in the text.
    BindInstanceType(i32),
}

/// SQL builder that allows interleaving `push_sql` with one or more
/// `Array<BigInt>` bind parameters.  Replaces the older pattern of inlining
/// `ANY(ARRAY[1,2,3]::bigint[])` into raw SQL text, which produced a fresh
/// prepared-statement entry per distinct id vector.  Using bind parameters
/// keeps the statement text constant, so the PostgreSQL plan cache (and
/// `pg_stat_statements`) sees one query shape per logical query.
///
/// Usage (inside a [`FilterLeaf`] implementation):
/// ```rust,ignore
/// EphSqlFragment::<Bool>::builder()
///     .sql("NOT EXISTS (SELECT 1 FROM index.symbol_instances op \
///                       WHERE op.id = ANY(")
///     .bind(self.parent_ids.clone())
///     .sql(") AND ")
///     .eph_visibility("op.layer", vis)
///     .sql(")")
///     .build()
/// ```
#[derive(Debug, Clone)]
pub(crate) struct EphSqlFragment<ST> {
    parts: Vec<EphSqlPart>,
    _marker: PhantomData<ST>,
}

pub(crate) struct EphSqlBuilder<ST> {
    parts: Vec<EphSqlPart>,
    _marker: PhantomData<ST>,
}

impl<ST> EphSqlFragment<ST> {
    pub(crate) fn builder() -> EphSqlBuilder<ST> {
        EphSqlBuilder {
            parts: Vec::new(),
            _marker: PhantomData,
        }
    }
}

impl<ST> EphSqlBuilder<ST> {
    /// Append a literal SQL fragment.
    pub(crate) fn sql(mut self, s: impl Into<String>) -> Self {
        match self.parts.last_mut() {
            Some(EphSqlPart::Sql(buf)) => buf.push_str(&s.into()),
            _ => self.parts.push(EphSqlPart::Sql(s.into())),
        }
        self
    }

    /// Bind instance ids as an `Array<BigInt>` parameter at this position in
    /// the SQL, in the order given.
    pub(crate) fn bind(mut self, ids: Vec<SymbolInstanceId>) -> Self {
        self.parts.push(EphSqlPart::BindInstanceIds(ids));
        self
    }

    /// Bind symbol ids as one `Array<BigInt>` parameter.
    pub(crate) fn bind_symbols(mut self, ids: Vec<SymbolId>) -> Self {
        self.parts.push(EphSqlPart::BindSymbolIds(ids));
        self
    }

    /// The SUBQUERY-position layer condition for `column` under `vis`: the
    /// roots in the persistent half, roots ∪ chain otherwise (see
    /// [`EphVisibility::subquery_pred`]).  Not a member of the partition: a
    /// table here restates rows the read joins under their own members, or
    /// the read is one Combined query.
    ///
    /// One uniform shape: `column = ANY($layers)`.  Every row belongs to a
    /// layer, so visibility is always membership in an explicit set.
    pub(crate) fn eph_visibility(self, column: &str, vis: &EphVisibility) -> Self {
        self.layer_in(column, vis.subquery_layers())
    }

    /// `column = ANY($layers)`, the layers bound as one array.
    pub(crate) fn layer_in(mut self, column: &str, layers: Vec<i64>) -> Self {
        let sql = format!("{} = ANY(", column);
        match self.parts.last_mut() {
            Some(EphSqlPart::Sql(buf)) => buf.push_str(&sql),
            _ => self.parts.push(EphSqlPart::Sql(sql)),
        }
        self.parts.push(EphSqlPart::BindLayerIds(layers));
        self.parts.push(EphSqlPart::Sql(")".to_string()));
        self
    }

    /// The instance type `ty`, bound as one `Integer` parameter.
    pub(crate) fn instance_type(mut self, ty: crate::symbols::InstanceType) -> Self {
        self.parts.push(EphSqlPart::BindInstanceType(ty as i32));
        self
    }

    /// THE THING of the instance row `instance` (an alias of
    /// `symbol_instances`), with its symbol the key of one thing (`DECISIONS.md` §4g): a row of type
    /// `Containment` (a place over a file it holds) or `Sentinel` (a
    /// directory's own row, as the C indexer writes one) is a row of its
    /// container, whose thing is 0 (the container is its symbol); every
    /// other row is its own thing, its id.  Instance ids are never 0.
    pub(crate) fn thing(self, instance: &str) -> Self {
        self.sql(format!("CASE WHEN {instance}.instance_type IN ("))
            .instance_type(crate::symbols::InstanceType::Containment)
            .sql(", ")
            .instance_type(crate::symbols::InstanceType::Sentinel)
            .sql(format!(") THEN 0 ELSE {instance}.id END"))
    }

    /// THE THING of the instance row `instance` in a statement that stands
    /// for symbols when `by_symbol` (`DECISIONS.md` §4h, the word `symbol`):
    /// then 0 for every row (the statement's thing is the symbol, every
    /// instance one place of it), otherwise [`Self::thing`].
    pub(crate) fn thing_in(self, instance: &str, by_symbol: bool) -> Self {
        if by_symbol {
            self.sql("0::bigint")
        } else {
            self.thing(instance)
        }
    }

    /// `column` is the id of an instance in `set`: by array for ids already
    /// held, by subquery for a relation of the same statement (see
    /// [`InstanceSet`](super::relation::InstanceSet)).
    pub(crate) fn in_set(self, column: &str, set: &super::relation::InstanceSet) -> Self {
        use super::relation::InstanceSet;
        match set {
            InstanceSet::Ids(ids) => self
                .sql(format!("{column} = ANY("))
                .bind(ids.clone())
                .sql(")"),
            InstanceSet::Of(relation) => self.sql(relation.holds(column, "id")),
        }
    }

    pub(crate) fn build(self) -> EphSqlFragment<ST> {
        EphSqlFragment {
            parts: self.parts,
            _marker: PhantomData,
        }
    }
}

// ============================================================================
// EphVisibility — the capability token that enforces query partitioning
// ============================================================================

/// Capability token for layer visibility in read queries: which layers each
/// table of one read may be in.
///
/// Query builders can only OBTAIN one from `Index::cached_load_partitioned`
/// (or the Combined constructor) — the constructors are `pub(crate)` and the
/// layer ids live inside the token, so a builder cannot embed the chain into
/// a persistent-half query, cannot skip the partition, and (because keys are
/// rendered from the final SQL) cannot under-key a cache entry.
///
/// EVERY READ NAMES ITS LAYERS.  Every occurrence of a layered table
/// (`symbols`, `symbol_instances`, `symbol_refs`, `objects`) in a read carries
/// a condition on its `layer`, rendered by this token, and a test over every
/// SQL text of the suite (`sql/layers_named.rs`) fails on one that does not.
/// What the condition admits follows from where a row of the table can be:
///
/// | Table | Rendered by | Persistent half | Ephemeral arm `d` | Combined |
/// |---|---|---|---|---|
/// | `symbols`, `symbol_instances`, `symbol_refs` joined into the read | [`Self::pred`] (a member) | roots | member `d`: chain; before it: roots; after it: roots ∪ chain | roots ∪ chain |
/// | an instance whose symbol a read looks for (`targets_symbols_of`: read by a semi-join, or held and bound by the instance's layer) | [`Self::witness`] (a member) | roots | as above, and at `d`: a chain row whose symbol no root row gives | roots ∪ chain |
/// | a table in a step or subquery that restates rows the read joins (the candidates of a read) | [`Self::subquery_pred`] | roots | roots ∪ chain | roots ∪ chain |
/// | an instance a read takes from such a step (`find_edges_between`'s two ends) | [`Self::step_member`] (a member) | the step's | member `d`: chain; before it: not the chain; after it: the step's | the step's |
/// | `objects` | [`Self::object_pred`] | roots | roots | roots |
///
/// The facts behind it, from the data model:
///
/// - Every row has a layer, and `(id > 0) = (layer > 0)` on every layered
///   table: root layers are positive, ephemeral ones negative.
/// - A persistent row refers to persistent rows only: it was written before
///   any ephemeral layer existed (an upload), so its symbol, its object and
///   the symbol it names are in its own root.  So the persistent half, which
///   is the read with every table at the roots, is closed: a root row never
///   reaches a chain row by id.
/// - An ephemeral row may refer to a persistent row: a `search()` match is an
///   ephemeral instance of an ephemeral symbol in a persistent object, and
///   `layer { ephemeral_instance(symbol_id=…) }` makes an ephemeral instance
///   of a persistent symbol, `ephemeral_ref` an ephemeral reference to one.
///   It refers to nothing outside its root and its chain: a layer's rows are
///   written from the rows its parent chain sees.  So a symbol, instance or
///   reference reached by id from a visible row is at the roots or on the
///   chain, and an arm admits roots ∪ chain on every member but its driver.
/// - No object is ever in an ephemeral layer: a layer's populate writes
///   symbols, instances and references and never an object, and `layer { }`
///   refuses an object that is not one of a visible project.  (The canary's
///   object is in the canary layer, which no request sees.)  So the object
///   of any visible row is at the visible roots, in every half, and a
///   partitioned read has no object arm.  Copying the reaching row's array
///   would be wrong: in an arm driven by an instance it would put the
///   instance's object on the chain, where no object is.  (The layer-shard
///   scans of `loc` and `search` already ask for ephemeral objects,
///   `objects.layer < 0`, and find none; a layer that ever holds objects
///   makes `objects` a member like the other three.)
///
/// THE EPHEMERAL HALF IS DRIVEN FROM THE CHAIN.  The rows of a read that
/// involve a chain row are a union of arms, one per member (a table of the
/// read that can hold a chain row), in the order the builder renders them:
/// arm `d` has member `d` on the chain, the members before it at the roots
/// and those after it anywhere visible.  The arms are disjoint (a row is in
/// the arm of its first member on the chain) and together they are exactly
/// the rows with some member on the chain; the persistent half has every
/// member at the roots.  Each arm starts from a chain-only condition on an
/// indexed `layer` column, so with a chain that adds nothing every arm reads
/// nothing, where a guard over the persistent walk read all of it.
#[derive(Debug)]
pub struct EphVisibility {
    spec: VisibilitySpec,
    /// The visible projects, by name, with their ids (one per visible root):
    /// what a project test names, resolved without reading `projects`
    /// ([`Self::project_id`]).
    projects: Vec<(String, i32)>,
    /// How many members the builder has rendered so far ([`Self::pred`],
    /// [`Self::witness`]), in order.  Single-threaded on purpose: the token
    /// is created, threaded through a synchronous build closure and consumed
    /// within one loader call.
    members: std::cell::Cell<usize>,
}

impl EphVisibility {
    /// The persistent half: every table at the visible roots.
    pub(crate) fn root_only(eph: &EphContext) -> Self {
        Self::new(
            eph,
            VisibilitySpec::RootOnly {
                roots: eph.root_ids(),
            },
        )
    }

    /// Arm `driver` of the ephemeral half (see the type's doc).
    pub(crate) fn arm(eph: &EphContext, driver: usize) -> Self {
        Self::new(
            eph,
            VisibilitySpec::Arm {
                roots: eph.root_ids(),
                chain: eph.chain_ids(),
                driver,
            },
        )
    }

    /// The whole read, roots and chain together.
    pub(crate) fn combined(eph: &EphContext) -> Self {
        Self::new(
            eph,
            VisibilitySpec::Combined {
                roots: eph.root_ids(),
                chain: eph.chain_ids(),
            },
        )
    }

    fn new(eph: &EphContext, spec: VisibilitySpec) -> Self {
        Self {
            spec,
            projects: eph
                .roots()
                .iter()
                .map(|root| (root.name.clone(), root.project_id))
                .collect(),
            members: std::cell::Cell::new(0),
        }
    }

    /// The id of the visible project named `name`; `None` when no visible
    /// root is that project's.  Every visible row is in a visible root's
    /// project (a row is written in its project's root layer, or in a chain
    /// layer on it), so a test of a project by this id is the same test as
    /// one by name through `projects`, for every row a read can see.
    pub(crate) fn project_id(&self, name: &str) -> Option<i32> {
        self.projects
            .iter()
            .find(|(project, _)| project == name)
            .map(|(_, id)| *id)
    }

    /// Whether this is the whole read, roots and chain together: no half of
    /// a partition.
    pub(crate) fn is_combined(&self) -> bool {
        matches!(self.spec, VisibilitySpec::Combined { .. })
    }

    /// The members rendered so far: the arms a partitioned read has.
    pub(crate) fn members(&self) -> usize {
        self.members.get()
    }

    /// The next member's place, counted.
    fn next_member(&self) -> Member {
        let index = self.members.get();
        self.members.set(index + 1);
        match &self.spec {
            VisibilitySpec::RootOnly { .. } => Member::Roots,
            VisibilitySpec::Combined { .. } => Member::Visible,
            VisibilitySpec::Arm { driver, .. } => match index.cmp(driver) {
                std::cmp::Ordering::Less => Member::Roots,
                std::cmp::Ordering::Equal => Member::Chain,
                std::cmp::Ordering::Greater => Member::Visible,
            },
        }
    }

    /// The layer ids a member at `place` is bound to.
    fn layers(&self, place: Member) -> Vec<i64> {
        match place {
            Member::Roots => self.spec.roots().to_vec(),
            Member::Chain => self.spec.chain().to_vec(),
            Member::Visible => self.spec.visible(),
        }
    }

    /// The layer condition of a MEMBER: a symbol, instance or reference the
    /// read joins (fully qualified SQL name, e.g. `"index"."symbols"."layer"`
    /// or an alias like `"parent_decls"."layer"`).  The returned fragment
    /// applies to any Diesel query source (blanket `AppearsOnTable`), so DSL
    /// and raw-SQL builders use the same call.
    pub(crate) fn pred(&self, column: &str) -> EphSqlFragment<Bool> {
        let layers = self.layers(self.next_member());
        EphSqlFragment::<Bool>::builder()
            .layer_in(column, layers)
            .build()
    }

    /// The layer condition of a MEMBER whose rows come from a step of the
    /// same statement that already holds them to [`Self::subquery_pred`]'s
    /// layers (the instances of `find_edges_between`, read from its
    /// `candidates`): `None` where the member's layers are the step's (the
    /// persistent half, the Combined read, the members after an arm's
    /// driver); `col = ANY($chain)` for an arm's driver; and for a member
    /// before the driver, which is at the roots, `NOT (col = ANY($chain))`:
    /// the step holds roots ∪ chain, so that is the same rows.
    ///
    /// Both choices are a plan's matter, measured on the kernel.  The
    /// planner estimates `layer = ANY(…)` on a step's rows at a few percent
    /// whatever the array.  Rendered where it is redundant, on the edges
    /// read of `field("ops") { }`, that made it pair every candidate with
    /// every target (2,962,800 rows, 3.0 s, where the read without it takes
    /// 55 ms).  Rendered as `= ANY($roots)` before the driver, it made an
    /// arm walk all of `candidates` and rescan `targets` for each (124 ms);
    /// as `NOT (… = ANY($chain))` the side held to the chain leads (10 ms).
    pub(crate) fn step_member(&self, column: &str) -> Option<EphSqlFragment<Bool>> {
        let place = self.next_member();
        if self.layers(place) == self.subquery_layers() {
            return None;
        }
        let builder = EphSqlFragment::<Bool>::builder();
        Some(match place {
            Member::Roots => builder
                .sql("NOT (")
                .layer_in(column, self.spec.chain().to_vec())
                .sql(")")
                .build(),
            Member::Chain | Member::Visible => builder.layer_in(column, self.layers(place)).build(),
        })
    }

    /// The layer condition of a table in a step or subquery that restates
    /// rows the read joins under their own members (the candidates of a
    /// read): the roots in the persistent half, roots ∪ chain otherwise.
    /// Not a member: which half a row is in is decided by the joined rows.
    pub(crate) fn subquery_pred(&self, column: &str) -> EphSqlFragment<Bool> {
        EphSqlFragment::<Bool>::builder()
            .eph_visibility(column, self)
            .build()
    }

    /// The layer condition of an `objects` row: the visible roots, in every
    /// half (no object is in an ephemeral layer; see the type's doc).
    pub(crate) fn object_pred(&self, column: &str) -> EphSqlFragment<Bool> {
        EphSqlFragment::<Bool>::builder()
            .layer_in(column, self.spec.roots().to_vec())
            .build()
    }

    /// A member that a read tests by a semi-join (`… IN (SELECT …)`) or by
    /// values held from its rows (`… = ANY($symbols)`): where its witnesses
    /// may be, for [`EphSqlBuilder::targets_symbols_of`].
    pub(crate) fn witness(&self) -> Witness {
        match self.next_member() {
            Member::Chain => Witness::OnlyChain {
                chain: self.spec.chain().to_vec(),
                roots: self.spec.roots().to_vec(),
            },
            place => Witness::Within(self.layers(place)),
        }
    }

    /// The layers a SUBQUERY-position condition binds
    /// ([`EphSqlBuilder::eph_visibility`]).
    fn subquery_layers(&self) -> Vec<i64> {
        match &self.spec {
            VisibilitySpec::RootOnly { roots } => roots.clone(),
            VisibilitySpec::Arm { .. } | VisibilitySpec::Combined { .. } => self.spec.visible(),
        }
    }
}

/// Where a member is in one instantiation of a read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Member {
    Roots,
    Chain,
    Visible,
}

/// Where the rows a semi-join member reads may be ([`EphVisibility::witness`]).
#[derive(Debug, Clone)]
pub(crate) enum Witness {
    /// In these layers.
    Within(Vec<i64>),
    /// The driver of an arm: on the chain, and only where no root row gives
    /// the same value, since a value a root row gives is the persistent
    /// half's (or an earlier arm's) already.
    OnlyChain { chain: Vec<i64>, roots: Vec<i64> },
}

/// The layers of one instantiation of a read (see [`EphVisibility`]).
#[derive(Debug, Clone)]
pub enum VisibilitySpec {
    /// The persistent half: the visible root layers only.
    RootOnly { roots: Vec<i64> },
    /// One arm of the ephemeral half: member `driver` on the chain.
    Arm {
        roots: Vec<i64>,
        chain: Vec<i64>,
        driver: usize,
    },
    /// The whole read: roots and chain, one query.
    Combined { roots: Vec<i64>, chain: Vec<i64> },
}

impl VisibilitySpec {
    fn roots(&self) -> &[i64] {
        match self {
            VisibilitySpec::RootOnly { roots }
            | VisibilitySpec::Arm { roots, .. }
            | VisibilitySpec::Combined { roots, .. } => roots,
        }
    }

    fn chain(&self) -> &[i64] {
        match self {
            VisibilitySpec::RootOnly { .. } => &[],
            VisibilitySpec::Arm { chain, .. } | VisibilitySpec::Combined { chain, .. } => chain,
        }
    }

    /// Roots, then the chain: [`EphContext::visible_ids`].
    fn visible(&self) -> Vec<i64> {
        let mut ids = self.roots().to_vec();
        ids.extend_from_slice(self.chain());
        ids
    }
}

impl<ST: 'static + Send + diesel::sql_types::SingleValue> Expression for EphSqlFragment<ST> {
    type SqlType = ST;
}

impl<ST: 'static + Send> QueryFragment<Pg> for EphSqlFragment<ST> {
    fn walk_ast<'b>(&'b self, mut pass: AstPass<'_, 'b, Pg>) -> diesel::QueryResult<()> {
        for part in &self.parts {
            match part {
                EphSqlPart::Sql(s) => pass.push_sql(s),
                EphSqlPart::BindLayerIds(arr) => {
                    pass.push_bind_param::<diesel::sql_types::Array<BigInt>, _>(arr)?;
                }
                EphSqlPart::BindInstanceIds(arr) => {
                    pass.push_bind_param::<diesel::sql_types::Array<BigInt>, _>(arr)?;
                }
                EphSqlPart::BindSymbolIds(arr) => {
                    pass.push_bind_param::<diesel::sql_types::Array<BigInt>, _>(arr)?;
                }
                EphSqlPart::BindInstanceType(ty) => {
                    pass.push_bind_param::<diesel::sql_types::Integer, _>(ty)?;
                }
            }
        }
        Ok(())
    }
}

impl<ST: 'static + Send + diesel::sql_types::SingleValue, QS> SelectableExpression<QS>
    for EphSqlFragment<ST>
{
}
impl<ST: 'static + Send + diesel::sql_types::SingleValue, QS> AppearsOnTable<QS>
    for EphSqlFragment<ST>
{
}

impl<ST> QueryId for EphSqlFragment<ST> {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl<ST: 'static + Send + diesel::sql_types::SingleValue, GB> ValidGrouping<GB>
    for EphSqlFragment<ST>
{
    type IsAggregate = is_aggregate::No;
}

// ============================================================================
// Bool expression type aliases — one per query context
// ============================================================================

type CurrentQS = SymbolInstanceProjectObjectJoin;
type ParentsQS = ParentsJoinSource;
type ChildrenQS = ChildrenJoinSource;
type HasParentsQS = HasParentsJoinSource;
type HasChildrenQS = HasChildrenJoinSource;

pub type CurrentBoolExpr = Box<dyn BoxableExpression<CurrentQS, Pg, SqlType = Bool>>;
pub type ParentsBoolExpr = Box<dyn BoxableExpression<ParentsQS, Pg, SqlType = Bool>>;
pub type ChildrenBoolExpr = Box<dyn BoxableExpression<ChildrenQS, Pg, SqlType = Bool>>;
pub type HasParentsBoolExpr = Box<dyn BoxableExpression<HasParentsQS, Pg, SqlType = Bool>>;
pub type HasChildrenBoolExpr = Box<dyn BoxableExpression<HasChildrenQS, Pg, SqlType = Bool>>;
/// Object-level predicates (used by `search()` to scope its content scan).  Most
/// filters do not constrain at the object layer (they only narrow symbols/instances)
/// and so return `None`.  `ProjectFilterMixin` is the headline implementor today —
/// it restricts to objects in a given project.
pub type ObjectsBoolExpr =
    Box<dyn BoxableExpression<index_schema::objects::table, Pg, SqlType = Bool>>;

// ============================================================================
// FilterLeaf trait and CompositeFilter
// ============================================================================

/// Helper trait enabling `Clone` for `Box<dyn FilterLeaf>`.
/// Automatically implemented for all `FilterLeaf + Clone` types.
pub trait FilterLeafClone {
    fn clone_box(&self) -> Box<dyn FilterLeaf>;
}

impl<T: 'static + FilterLeaf + Clone> FilterLeafClone for T {
    fn clone_box(&self) -> Box<dyn FilterLeaf> {
        Box::new(self.clone())
    }
}

impl Clone for Box<dyn FilterLeaf> {
    fn clone(&self) -> Self {
        self.clone_box()
    }
}

/// A leaf filter that produces Diesel boolean expressions for each query context.
/// Each method returns `None` if this leaf does not constrain that query context.
///
/// A leaf is a predicate on ONE symbol row: the row a read selects
/// (`current_expr`), the neighbour row a derive read fetches (the four
/// `derive_*` channels), or the row's object (`objects_expr`).  How a read
/// walks to its neighbours is not a leaf but a [`super::Traversal`], so a
/// tree of leaves -- and the [`NodePredicate`] that wraps one -- cannot hold
/// it.
///
/// The eph-visible contexts receive the [`EphVisibility`] token: leaves that
/// need chain visibility inside their SQL (subqueries) MUST render it
/// through the token (they no longer hold an `EphContext` of their own), so
/// a persistent-branch instantiation cannot accidentally embed the chain.
pub trait FilterLeaf: std::fmt::Debug + FilterLeafClone + Send + Sync {
    fn current_expr(&self, _vis: &EphVisibility) -> Option<CurrentBoolExpr> {
        None
    }

    // Directional DERIVE predicates (M4).  These express "the RECEIVER symbol
    // matches this leaf" against the neighbour symbol a derive read fetches —
    // the child (canonical `symbols`), the ref parent (`parent_symbols`), the
    // contained child (`contained_symbols`), or the container parent
    // (`container_symbols`).  They are a SEPARATE channel from the family
    // channels of [`super::Traversal`]: those relate a node to its
    // displayed neighbourhood (where the current node's type must NOT
    // restrict its neighbours), whereas these restrict the derived set to
    // the receiver's own predicate.  Called ONLY by
    // `find_child_instance_ids` / `find_parent_instance_ids`.
    //
    // Every leaf a statement's words can write has all four (roadmap unit
    // L2c), so the derive applies a statement's exclusions and hidden set
    // before its LIMIT; a leaf without one is read under the polarity rule
    // of the compose methods (`CompositeFilter`), never negated.
    fn derive_child_expr(&self, _vis: &EphVisibility) -> Option<ChildrenBoolExpr> {
        None
    }
    fn derive_parent_expr(&self, _vis: &EphVisibility) -> Option<ParentsBoolExpr> {
        None
    }
    fn derive_has_child_expr(&self, _vis: &EphVisibility) -> Option<HasChildrenBoolExpr> {
        None
    }
    fn derive_has_parent_expr(&self, _vis: &EphVisibility) -> Option<HasParentsBoolExpr> {
        None
    }
    /// Whether `derive_has_child_expr` returns Some — the shape probe for the
    /// has-children fast path in the derive read (beside
    /// [`super::Traversal::constrains_has_children`]).  MUST stay consistent
    /// with the expr method.
    fn constrains_derive_has_children(&self) -> bool {
        false
    }

    /// Object-level predicate, used by `search()` to scope its content scan.
    /// Returns `None` for filters that only constrain at the symbol/instance layer.
    ///
    /// **Contract — implementations MUST NOT vary with `EphContext`.**  The
    /// partitioned cache's root shards (search, loc) are keyed WITHOUT the
    /// ephemeral chain, on the assumption that everything their populate
    /// SQL consumes — which for `search()` is exactly this expression — is
    /// chain-independent.  An eph-sensitive `objects_expr` would change the
    /// root shard's content while its key stays constant: the first chain to
    /// populate the root shard would poison it for every other chain.  If a
    /// filter genuinely needs eph-scoped object visibility, it must NOT go
    /// through this hook — it belongs in the selection-shard half (whose key
    /// folds the chain and the verb's `selection_extra`).  The regression
    /// test `search_root_shard_reused_with_filters_across_eph_change` fences this.
    fn objects_expr(&self) -> Option<ObjectsBoolExpr> {
        None
    }

    /// Canonical hash of this leaf's semantic state for cache-key composition.
    ///
    /// Used by verbs whose ephemeral layer is parameterised on the surrounding
    /// command's filters (currently `search()`).  Each impl writes a discriminator
    /// followed by length-prefixed bytes of its semantic fields, deterministically.
    ///
    /// The hash MUST NOT include ephemeral state such as the active `EphContext`
    /// (those vary across calls and would fragment the cache without changing
    /// the result).  Hash only fields that affect which rows are matched.
    fn hash_into(&self, h: &mut Sha256);

    /// What this leaf fixes of the symbol row, when all it says is that one
    /// column of the row has one of a few known values: the leaf name, the
    /// full name, the type, the project, the package.  `None` for a leaf that
    /// says anything else (a glob, a compound name, a containment test).
    ///
    /// It is read to refuse a conjunction that can never match (`"a" and
    /// "b"`, `func and data`), so it is the leaf describing the predicate it
    /// renders, never a second reading of the query text: two leaves that
    /// [`Fixed::excludes`] each other are never true of one row.
    fn fixes(&self) -> Option<Fixed> {
        None
    }
}

/// One column of the symbol row held to known values ([`FilterLeaf::fixes`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fixed {
    /// `symbols.leaf_name` equals this.
    LeafName(String),
    /// `symbols.name` equals this.
    FullName(String),
    /// `symbols.symbol_type` is one of these.
    SymbolType(Vec<i32>),
    /// The row's project is named this.
    Project(String),
    /// `symbols.symbol_path` lies strictly below this ltree path.
    Under(String),
}

impl Fixed {
    /// No row holds both: the same column, held to values that share none.
    /// Two package paths exclude each other when neither lies under the
    /// other (`k8s.io` and `k8s.io.klog` do not: a symbol of klog is below
    /// both).
    pub fn excludes(&self, other: &Fixed) -> bool {
        use Fixed::*;
        match (self, other) {
            (LeafName(a), LeafName(b)) | (FullName(a), FullName(b)) | (Project(a), Project(b)) => {
                a != b
            }
            (SymbolType(a), SymbolType(b)) => !a.iter().any(|t| b.contains(t)),
            (Under(a), Under(b)) => {
                let below = |path: &str, base: &str| {
                    path == base
                        || path
                            .strip_prefix(base)
                            .is_some_and(|rest| rest.starts_with('.'))
                };
                !below(a, b) && !below(b, a)
            }
            _ => false,
        }
    }

    /// The column, for a message: what one symbol has only one of.
    pub fn column(&self) -> &'static str {
        match self {
            Fixed::LeafName(_) | Fixed::FullName(_) => "name",
            Fixed::SymbolType(_) => "type",
            Fixed::Project(_) => "project",
            Fixed::Under(_) => "package",
        }
    }
}

#[cfg(test)]
mod fixed_tests {
    use super::*;

    fn fixed(leaf: impl FilterLeaf) -> Fixed {
        leaf.fixes().expect("the leaf fixes a column")
    }

    #[test]
    fn leaves_of_one_column_with_no_common_value_exclude_each_other() {
        let a = fixed(LeafNameMixin::new("a", true));
        let b = fixed(LeafNameMixin::new("b", true));
        assert!(a.excludes(&b));
        assert!(!a.excludes(&fixed(LeafNameMixin::new("a", true))));

        let func = fixed(SymbolTypeMixin::new(SYMBOL_TYPE_FUNCTION));
        let data = fixed(SymbolTypeMixin::new(SYMBOL_TYPE_DATA));
        assert!(func.excludes(&data));
        let some = fixed(DefaultSymbolTypeMixin::new(vec![
            SYMBOL_TYPE_DATA,
            SYMBOL_TYPE_MACRO,
        ]));
        assert!(!some.excludes(&data));
        assert!(some.excludes(&func));

        let p = fixed(ProjectFilterMixin::new("linux"));
        assert!(p.excludes(&fixed(ProjectFilterMixin::new("kueue"))));
        assert!(!p.excludes(&fixed(ProjectFilterMixin::new("linux"))));

        let f = fixed(ExactNameMixin::new("/linux/a.c"));
        assert!(f.excludes(&fixed(ExactNameMixin::new("/linux/b.c"))));
    }

    #[test]
    fn packages_exclude_each_other_only_when_neither_lies_under_the_other() {
        let under = |p: &str| fixed(PackageDescendantLeaf::new(p).unwrap());
        assert!(!under("k8s.io").excludes(&under("k8s.io/klog/v2")));
        assert!(!under("k8s.io/klog/v2").excludes(&under("k8s.io")));
        assert!(under("k8s.io/klog").excludes(&under("k8s.io/api")));
        // A path is a run of whole labels: `fmt` is not under `fm`.
        assert!(under("fm").excludes(&under("fmt")));
    }

    #[test]
    fn different_columns_never_exclude_each_other() {
        let name = fixed(LeafNameMixin::new("a", true));
        let full = fixed(ExactNameMixin::new("b"));
        let ty = fixed(SymbolTypeMixin::new(SYMBOL_TYPE_FUNCTION));
        assert!(!name.excludes(&full));
        assert!(!name.excludes(&ty));
    }
}

/// Composable filter tree (AND, OR, NOT, Leaf) for building Diesel WHERE clauses.
#[derive(Clone, Debug)]
pub enum CompositeFilter {
    And(Vec<CompositeFilter>),
    Or(Vec<CompositeFilter>),
    Not(Box<CompositeFilter>),
    Leaf(Box<dyn FilterLeaf>),
}

impl CompositeFilter {
    /// Shorthand: wrap a FilterLeaf in a Leaf variant.
    pub fn leaf(leaf: impl FilterLeaf + 'static) -> Self {
        CompositeFilter::Leaf(Box::new(leaf))
    }

    /// Shorthand: AND of children. Flattens single-child case.
    pub fn and(children: Vec<CompositeFilter>) -> Self {
        match children.len() {
            0 => CompositeFilter::And(vec![]),
            1 => children.into_iter().next().unwrap(),
            _ => CompositeFilter::And(children),
        }
    }

    /// Shorthand: OR of children. Flattens single-child case.
    pub fn or(children: Vec<CompositeFilter>) -> Self {
        match children.len() {
            0 => CompositeFilter::Or(vec![]),
            1 => children.into_iter().next().unwrap(),
            _ => CompositeFilter::Or(children),
        }
    }

    /// Shorthand: NOT. Eliminates double negation.
    pub fn not(inner: CompositeFilter) -> Self {
        match inner {
            CompositeFilter::Not(inner_inner) => *inner_inner,
            _ => CompositeFilter::Not(Box::new(inner)),
        }
    }
}

// Fold helpers — compose N boxed bool expressions with AND or OR.
//
// THE FOLD IS BALANCED: neighbours are joined in pairs, then the pairs, until
// one expression is left, so n terms nest ceil(log2 n) deep.  Joined one at a
// time (`((a OR b) OR c) OR d`, each term wrapping all before it) they nested
// n deep, and diesel walks an expression by recursion -- to write its SQL,
// to collect its binds, to drop it -- three frames a level.  On the 2 MiB
// stack of an actix worker the walk overflowed at 2 898 terms in a debug
// build and at 11 881 in a release build (the drop at 16 333 and 43 584),
// and a stack overflow aborts the process.  A statement holds at most
// `MAX_STATEMENT_TERMS` (askld), but the list folded here is longer than
// one statement's: an exclusion is carried into every scope below, so the
// innermost statement of the deepest nest conjoins the exclusions of all 64.
// Balanced, 200 000 terms are 18 levels.
//
// The terms keep their order, and so do their binds; only parentheses move,
// and from four terms on (`(a OR b) OR (c OR d)`): one, two and three terms
// are the text they were.  An `AND` or an `OR` means the same however it is
// parenthesised, and Postgres flattens either into one list before planning.
fn fold_balanced<T>(mut terms: Vec<T>, join: impl Fn(T, T) -> T) -> Option<T> {
    while terms.len() > 1 {
        let mut pairs = Vec::with_capacity(terms.len().div_ceil(2));
        let mut rest = terms.into_iter();
        while let Some(left) = rest.next() {
            pairs.push(match rest.next() {
                Some(right) => join(left, right),
                None => left,
            });
        }
        terms = pairs;
    }
    terms.pop()
}

pub(super) fn fold_and<QS: 'static>(
    exprs: Vec<Box<dyn BoxableExpression<QS, Pg, SqlType = Bool>>>,
) -> Option<Box<dyn BoxableExpression<QS, Pg, SqlType = Bool>>> {
    fold_balanced(exprs, |left, right| {
        Box::new(left.and(right)) as Box<dyn BoxableExpression<QS, Pg, SqlType = Bool>>
    })
}

fn fold_or<QS: 'static>(
    exprs: Vec<Box<dyn BoxableExpression<QS, Pg, SqlType = Bool>>>,
) -> Option<Box<dyn BoxableExpression<QS, Pg, SqlType = Bool>>> {
    fold_balanced(exprs, |left, right| {
        Box::new(left.or(right)) as Box<dyn BoxableExpression<QS, Pg, SqlType = Bool>>
    })
}

// Composition methods — produce a single Diesel expression from the filter tree.
//
// A channel's rendering of a tree is a predicate that admits AT LEAST the rows
// the tree admits: a read under it is a pre-read, and the statement's whole
// predicate is applied after it (`current`, by the by-id re-read every derive
// is followed by).  `None` = "no constraint in this channel" = admits every
// row.  A leaf with no expression for a channel renders `None` there.
//
// So each rendering also says whether it is EXACT (admits exactly the rows
// the tree admits) or only WIDER:
//
//   leaf:  exact iff it has an expression for the channel.
//   AND:   the AND of the children's renderings (a `None` child dropped, the
//          identity); exact iff every child is.
//   OR:    `None` as soon as one child is `None` (OR with "everything" is
//          everything); else the OR of the renderings; exact iff every child
//          is.  The empty OR is FALSE, exact.
//   NOT:   THE POLARITY RULE (roadmap unit L2c): the negation of the inner
//          rendering only when that rendering is exact; otherwise the whole
//          `NOT` is absent (`None`, wider).  Negating a wider rendering would
//          admit FEWER rows than the tree: `not (func and "a")` read as
//          `not func` by a channel with no expression for the name leaves out
//          rows the user kept, in a read that runs before its LIMIT, where no
//          re-read can bring them back.  Dropping the whole `not` is safe
//          wherever the full read follows.
//
// One rule for every channel: `current`, the four derive channels and
// `objects`.
macro_rules! compose_method_vis {
    ($method:ident, $rendered:ident, $leaf_method:ident, $expr_type:ty) => {
        pub(crate) fn $method(&self, vis: &EphVisibility) -> Option<$expr_type> {
            self.$rendered(vis).0
        }

        /// The rendering and whether it is exact (see the rule above).
        fn $rendered(&self, vis: &EphVisibility) -> (Option<$expr_type>, bool) {
            match self {
                CompositeFilter::Leaf(leaf) => {
                    let expr = leaf.$leaf_method(vis);
                    let exact = expr.is_some();
                    (expr, exact)
                }
                CompositeFilter::And(children) => {
                    // None children are dropped (no constraint = identity for AND).
                    // Empty result from fold_and = None = match everything.
                    let mut exact = true;
                    let mut exprs = Vec::with_capacity(children.len());
                    for child in children {
                        let (expr, child_exact) = child.$rendered(vis);
                        exact &= child_exact;
                        exprs.extend(expr);
                    }
                    (fold_and(exprs), exact)
                }
                CompositeFilter::Or(children) => {
                    if children.is_empty() {
                        // Empty OR = match nothing.
                        return (
                            Some(Box::new(OwnedSql::<Bool>::new("FALSE".into())) as $expr_type),
                            true,
                        );
                    }
                    let mut exact = true;
                    let mut exprs = Vec::with_capacity(children.len());
                    for child in children {
                        match child.$rendered(vis) {
                            // A child with no constraint means "match everything" —
                            // OR with "everything" is "everything".
                            (None, _) => return (None, false),
                            (Some(expr), child_exact) => {
                                exact &= child_exact;
                                exprs.push(expr);
                            }
                        }
                    }
                    (fold_or(exprs), exact)
                }
                // The polarity rule: only an exact rendering is negated.
                CompositeFilter::Not(inner) => match inner.$rendered(vis) {
                    (Some(e), true) => (Some(Box::new(diesel::dsl::not(e)) as $expr_type), true),
                    _ => (None, false),
                },
            }
        }
    };
}

impl CompositeFilter {
    compose_method_vis!(
        compose_current,
        rendered_current,
        current_expr,
        CurrentBoolExpr
    );

    // M4 derive-read channel (see `FilterLeaf::derive_*_expr`).
    compose_method_vis!(
        compose_derive_child,
        rendered_derive_child,
        derive_child_expr,
        ChildrenBoolExpr
    );
    compose_method_vis!(
        compose_derive_parent,
        rendered_derive_parent,
        derive_parent_expr,
        ParentsBoolExpr
    );
    compose_method_vis!(
        compose_derive_has_children,
        rendered_derive_has_children,
        derive_has_child_expr,
        HasChildrenBoolExpr
    );
    compose_method_vis!(
        compose_derive_has_parents,
        rendered_derive_has_parents,
        derive_has_parent_expr,
        HasParentsBoolExpr
    );

    /// Whether `compose_derive_has_children` would return Some — the shape
    /// probe for the has-children fast path of the M4 derive channel,
    /// WITHOUT building (and discarding) the boxed expression tree.  Mirrors
    /// the compose macro's rules exactly, the polarity rule included.
    pub(crate) fn constrains_derive_has_children(&self) -> bool {
        self.derive_has_children_shape().0
    }

    /// `(Some?, exact?)` of the has-children derive rendering.
    fn derive_has_children_shape(&self) -> (bool, bool) {
        match self {
            CompositeFilter::Leaf(leaf) => {
                let some = leaf.constrains_derive_has_children();
                (some, some)
            }
            CompositeFilter::And(children) => {
                children.iter().fold((false, true), |(some, exact), child| {
                    let (child_some, child_exact) = child.derive_has_children_shape();
                    (some || child_some, exact && child_exact)
                })
            }
            CompositeFilter::Or(children) => {
                let mut exact = true;
                for child in children {
                    match child.derive_has_children_shape() {
                        (false, _) => return (false, false),
                        (true, child_exact) => exact &= child_exact,
                    }
                }
                (true, exact)
            }
            CompositeFilter::Not(inner) => match inner.derive_has_children_shape() {
                (true, true) => (true, true),
                _ => (false, false),
            },
        }
    }

    /// Object-level composition for `search()`; tokenless on purpose — the
    /// `objects_expr` contract requires chain-independence.  The same rules
    /// as the other channels, the polarity rule included.
    pub(crate) fn compose_objects(&self) -> Option<ObjectsBoolExpr> {
        self.rendered_objects().0
    }

    fn rendered_objects(&self) -> (Option<ObjectsBoolExpr>, bool) {
        match self {
            CompositeFilter::Leaf(leaf) => {
                let expr = leaf.objects_expr();
                let exact = expr.is_some();
                (expr, exact)
            }
            CompositeFilter::And(children) => {
                let mut exact = true;
                let mut exprs = Vec::with_capacity(children.len());
                for child in children {
                    let (expr, child_exact) = child.rendered_objects();
                    exact &= child_exact;
                    exprs.extend(expr);
                }
                (fold_and(exprs), exact)
            }
            CompositeFilter::Or(children) => {
                if children.is_empty() {
                    return (
                        Some(Box::new(OwnedSql::<Bool>::new("FALSE".into())) as ObjectsBoolExpr),
                        true,
                    );
                }
                let mut exact = true;
                let mut exprs = Vec::with_capacity(children.len());
                for child in children {
                    match child.rendered_objects() {
                        (None, _) => return (None, false),
                        (Some(expr), child_exact) => {
                            exact &= child_exact;
                            exprs.push(expr);
                        }
                    }
                }
                (fold_or(exprs), exact)
            }
            CompositeFilter::Not(inner) => match inner.rendered_objects() {
                (Some(e), true) => (Some(Box::new(diesel::dsl::not(e)) as ObjectsBoolExpr), true),
                _ => (None, false),
            },
        }
    }

    /// Canonical hash of the filter tree.  Verbs that build an ephemeral layer
    /// whose contents depend on the surrounding command's filters (currently
    /// `search()`) mix this into their layer cache key so that different
    /// filter compositions produce different layers.
    ///
    /// Recursion encodes the tree shape: a one-byte discriminator per variant,
    /// a length prefix for And/Or, and `hash_into` of each child.
    pub(crate) fn hash_into(&self, h: &mut Sha256) {
        match self {
            CompositeFilter::Leaf(leaf) => {
                h.update([0u8]);
                leaf.hash_into(h);
            }
            CompositeFilter::And(children) => {
                h.update([1u8]);
                h.update((children.len() as u32).to_le_bytes());
                for c in children {
                    c.hash_into(h);
                }
            }
            CompositeFilter::Or(children) => {
                h.update([2u8]);
                h.update((children.len() as u32).to_le_bytes());
                for c in children {
                    c.hash_into(h);
                }
            }
            CompositeFilter::Not(inner) => {
                h.update([3u8]);
                inner.hash_into(h);
            }
        }
    }
}

/// A predicate on one symbol row: what a statement's words say about the
/// rows it selects, as a read is asked it.
///
/// It wraps a [`CompositeFilter`] and answers that tree's one-row channels
/// only: the row a read selects ([`Self::compose_current`]), the neighbour
/// row a derive read fetches (the four `compose_derive_*`), and the row's
/// object ([`Self::compose_objects`]).  How a read walks to the neighbours is
/// a [`super::Traversal`], beside it and never inside it: a traversal is not
/// a [`FilterLeaf`], so no tree, and no node predicate, can be built holding
/// one.
///
/// ```compile_fail,E0277
/// use index::db_diesel::{NodePredicate, Traversal, TraversalMode};
/// let listing = Traversal::default().direct_only(TraversalMode::Unfolded);
/// let _ = NodePredicate::leaf(listing);
/// ```
///
/// while a node leaf is a node predicate:
///
/// ```
/// use index::db_diesel::{ExactNameMixin, NodePredicate};
/// let _ = NodePredicate::leaf(ExactNameMixin::new("x"));
/// ```
///
/// No node leaf consults rows of the ephemeral chain beyond the selected
/// row's own visibility, so a read under a node predicate is partitioned
/// exactly (only a traversal's outer-parent bound consults other rows,
/// [`super::Traversal::outer_parent`]).
#[derive(Clone, Debug)]
pub struct NodePredicate(CompositeFilter);

impl NodePredicate {
    pub fn new(filter: CompositeFilter) -> Self {
        Self(filter)
    }

    /// One leaf.
    pub fn leaf(leaf: impl FilterLeaf + 'static) -> Self {
        Self(CompositeFilter::leaf(leaf))
    }

    /// The conjunction of `parts` ([`CompositeFilter::and`]); the empty
    /// conjunction admits every row.
    pub fn and(parts: Vec<CompositeFilter>) -> Self {
        Self(CompositeFilter::and(parts))
    }

    /// The tree, to conjoin with terms of a caller's own.
    pub fn filter(&self) -> &CompositeFilter {
        &self.0
    }

    pub fn compose_current(&self, vis: &EphVisibility) -> Option<CurrentBoolExpr> {
        self.0.compose_current(vis)
    }

    pub fn compose_derive_child(&self, vis: &EphVisibility) -> Option<ChildrenBoolExpr> {
        self.0.compose_derive_child(vis)
    }

    pub fn compose_derive_parent(&self, vis: &EphVisibility) -> Option<ParentsBoolExpr> {
        self.0.compose_derive_parent(vis)
    }

    pub fn compose_derive_has_children(&self, vis: &EphVisibility) -> Option<HasChildrenBoolExpr> {
        self.0.compose_derive_has_children(vis)
    }

    pub fn compose_derive_has_parents(&self, vis: &EphVisibility) -> Option<HasParentsBoolExpr> {
        self.0.compose_derive_has_parents(vis)
    }

    /// Whether [`Self::compose_derive_has_children`] returns `Some`.
    pub fn constrains_derive_has_children(&self) -> bool {
        self.0.constrains_derive_has_children()
    }

    /// Object-level composition for `search()`; tokenless on purpose — the
    /// `objects_expr` contract requires chain-independence.
    pub fn compose_objects(&self) -> Option<ObjectsBoolExpr> {
        self.0.compose_objects()
    }

    /// The tree's canonical hash ([`CompositeFilter::hash_into`]), for the
    /// cache keys of layers whose contents depend on the predicate.
    pub fn hash_into(&self, h: &mut Sha256) {
        self.0.hash_into(h)
    }
}

// ============================================================================
// FilterLeaf implementations — one per mixin struct
// ============================================================================

/// Extract the last normalized token from a symbol name, matching the DB trigger's
/// `subpath(symbol_path, nlevel(symbol_path) - 1)` computation.
/// Falls back to "unknown" to match `symbol_name_to_ltree`'s COALESCE behavior.
fn extract_leaf_token(name: &str, dot_is_separator: bool) -> String {
    use std::borrow::Cow;
    let normalized: Cow<str> = if dot_is_separator {
        Cow::Borrowed(name)
    } else {
        Cow::Owned(name.replace('.', "_"))
    };
    normalize_symbol_tokens(&normalized)
        .pop()
        .unwrap_or_else(|| "unknown".to_string())
}

#[derive(Debug, Clone)]
pub struct CompoundNameMixin {
    lquery: Option<String>,
    leaf_token: Option<String>,
    /// The labels `lquery` requires, taken from the same tokenisation that
    /// built it.  Emitted as a containment pre-filter so the query has an
    /// access path the planner can actually cost; empty exactly when
    /// `lquery` is `None`.
    tokens: Vec<String>,
}

impl CompoundNameMixin {
    pub fn new(compound_name: &str) -> Self {
        Self::with_options(compound_name, false, true)
    }

    pub fn new_leaf_anchored(compound_name: &str) -> Self {
        Self::with_options(compound_name, true, true)
    }

    pub fn with_options(compound_name: &str, leaf_anchored: bool, dot_is_separator: bool) -> Self {
        let leaf_token = if leaf_anchored {
            Some(extract_leaf_token(compound_name, dot_is_separator))
        } else {
            None
        };
        let (lquery, tokens) =
            match build_lquery_and_tokens(compound_name, leaf_anchored, dot_is_separator) {
                Some((lquery, tokens)) => (Some(lquery), tokens),
                None => (None, Vec::new()),
            };
        // Constructor-enforced invariant: these tokens get interpolated into
        // SQL by `path_tokens_contains_sql`, and they originate in user query
        // text.  What makes that safe is `normalize_symbol_tokens` filtering
        // through `is_leaf_char`.  Assert it here so widening `is_leaf_char`
        // fails loudly instead of opening an injection hole.
        assert!(
            tokens
                .iter()
                .all(|t| !t.is_empty() && t.chars().all(is_leaf_char)),
            "symbol path tokens must be [A-Za-z0-9_]+ before interpolation, got {tokens:?}",
        );
        Self {
            lquery,
            leaf_token,
            tokens,
        }
    }
}

impl CompoundNameMixin {
    /// Path predicates (token containment + lquery recheck) qualified to
    /// `col` (e.g. `"parent_symbols.symbol_path"`).  Raw, type-erased SQL, so
    /// they box into any query source — the M4 derive variants reuse them
    /// against the receiver's alias.  Emitted together or not at all.
    fn derive_path_parts<QS: 'static>(
        &self,
        col: &str,
    ) -> Vec<Box<dyn BoxableExpression<QS, Pg, SqlType = Bool>>> {
        let mut parts: Vec<Box<dyn BoxableExpression<QS, Pg, SqlType = Bool>>> = vec![];
        if !self.tokens.is_empty() {
            parts.push(Box::new(OwnedSql::<Bool>::new(path_tokens_contains_sql(
                col,
                &self.tokens,
            ))));
        }
        if let Some(ref lquery) = self.lquery {
            parts.push(Box::new(OwnedSql::<Bool>::new(ltree_filter_sql(
                col, lquery,
            ))));
        }
        parts
    }
}

impl FilterLeaf for CompoundNameMixin {
    // OPEN (L2c): a compound name whose every character is stripped has no
    // tokens and no lquery and renders `None` in every channel, which the
    // polarity rule reads as "no expression": under `not`, the whole `not`
    // is absent (before L2c, `not ("-*-" and func)` read `not func` in
    // `current`).  Whether such a name should match everything, nothing, or
    // be refused at parse is not decided; this keeps the reading that
    // leaves out no row.
    fn current_expr(&self, _vis: &EphVisibility) -> Option<CurrentBoolExpr> {
        let mut parts: Vec<CurrentBoolExpr> = vec![];
        if let Some(ref leaf) = self.leaf_token {
            parts.push(Box::new(
                index_schema::symbols::dsl::leaf_name.eq(leaf.clone()),
            ));
        }
        // The token containment is the access path and the lquery is the
        // recheck; they are emitted together, never one without the other.
        // Alone, the containment would over-match (it ignores order) and the
        // lquery would cost a full GiST walk -- see `ltree_filter_sql`.
        if !self.tokens.is_empty() {
            parts.push(Box::new(OwnedSql::<Bool>::new(path_tokens_contains_sql(
                "symbols.symbol_path",
                &self.tokens,
            ))));
        }
        if let Some(ref lquery) = self.lquery {
            parts.push(Box::new(OwnedSql::<Bool>::new(ltree_filter_sql(
                "symbols.symbol_path",
                lquery,
            ))));
        }
        fold_and(parts)
    }

    fn derive_child_expr(&self, _vis: &EphVisibility) -> Option<ChildrenBoolExpr> {
        let mut parts: Vec<ChildrenBoolExpr> = vec![];
        if let Some(ref leaf) = self.leaf_token {
            parts.push(Box::new(
                index_schema::symbols::dsl::leaf_name.eq(leaf.clone()),
            ));
        }
        parts.extend(self.derive_path_parts::<ChildrenQS>("symbols.symbol_path"));
        fold_and(parts)
    }
    fn derive_parent_expr(&self, _vis: &EphVisibility) -> Option<ParentsBoolExpr> {
        let mut parts: Vec<ParentsBoolExpr> = vec![];
        if let Some(ref leaf) = self.leaf_token {
            parts.push(Box::new(
                PARENT_SYMBOLS_ALIAS
                    .field(index_schema::symbols::dsl::leaf_name)
                    .eq(leaf.clone()),
            ));
        }
        parts.extend(self.derive_path_parts::<ParentsQS>("parent_symbols.symbol_path"));
        fold_and(parts)
    }
    fn derive_has_child_expr(&self, _vis: &EphVisibility) -> Option<HasChildrenBoolExpr> {
        let mut parts: Vec<HasChildrenBoolExpr> = vec![];
        if let Some(ref leaf) = self.leaf_token {
            parts.push(Box::new(
                CONTAINED_SYMBOL_ALIAS
                    .field(index_schema::symbols::dsl::leaf_name)
                    .eq(leaf.clone()),
            ));
        }
        parts.extend(self.derive_path_parts::<HasChildrenQS>("contained_symbols.symbol_path"));
        fold_and(parts)
    }
    fn derive_has_parent_expr(&self, _vis: &EphVisibility) -> Option<HasParentsBoolExpr> {
        let mut parts: Vec<HasParentsBoolExpr> = vec![];
        if let Some(ref leaf) = self.leaf_token {
            parts.push(Box::new(
                CONTAINER_SYMBOL_ALIAS
                    .field(index_schema::symbols::dsl::leaf_name)
                    .eq(leaf.clone()),
            ));
        }
        parts.extend(self.derive_path_parts::<HasParentsQS>("container_symbols.symbol_path"));
        fold_and(parts)
    }
    fn constrains_derive_has_children(&self) -> bool {
        true
    }

    fn hash_into(&self, h: &mut Sha256) {
        h.update(b"CompoundName");
        match &self.lquery {
            Some(s) => {
                h.update([1u8]);
                h.update((s.len() as u32).to_le_bytes());
                h.update(s.as_bytes());
            }
            None => h.update([0u8]),
        }
        match &self.leaf_token {
            Some(s) => {
                h.update([1u8]);
                h.update((s.len() as u32).to_le_bytes());
                h.update(s.as_bytes());
            }
            None => h.update([0u8]),
        }
        // Tokens are derived from the same tokenisation as `lquery` and so add
        // nothing today, but they are part of the emitted SQL: the hash has to
        // cover everything the predicate depends on, or a future change to how
        // tokens are derived would reuse another filter's cached rows.
        h.update((self.tokens.len() as u32).to_le_bytes());
        for t in &self.tokens {
            h.update((t.len() as u32).to_le_bytes());
            h.update(t.as_bytes());
        }
    }
}

/// LeafNameMixin - filters symbols by the last label of their symbol_path.
#[derive(Debug, Clone)]
pub struct LeafNameMixin {
    leaf_name: String,
}

impl LeafNameMixin {
    pub fn new(name: &str, dot_is_separator: bool) -> Self {
        Self {
            leaf_name: extract_leaf_token(name, dot_is_separator),
        }
    }
}

impl FilterLeaf for LeafNameMixin {
    fn current_expr(&self, _vis: &EphVisibility) -> Option<CurrentBoolExpr> {
        Some(Box::new(
            index_schema::symbols::dsl::leaf_name.eq(self.leaf_name.clone()),
        ))
    }

    // The derive channels (roadmap unit L2c): the same test on the neighbour
    // row a derive read fetches, so a name a statement leaves out is left
    // out inside the optional statement's read, before its LIMIT.
    fn derive_child_expr(&self, _vis: &EphVisibility) -> Option<ChildrenBoolExpr> {
        Some(Box::new(
            index_schema::symbols::dsl::leaf_name.eq(self.leaf_name.clone()),
        ))
    }
    fn derive_parent_expr(&self, _vis: &EphVisibility) -> Option<ParentsBoolExpr> {
        Some(Box::new(
            PARENT_SYMBOLS_ALIAS
                .field(index_schema::symbols::dsl::leaf_name)
                .eq(self.leaf_name.clone()),
        ))
    }
    fn derive_has_child_expr(&self, _vis: &EphVisibility) -> Option<HasChildrenBoolExpr> {
        Some(Box::new(
            CONTAINED_SYMBOL_ALIAS
                .field(index_schema::symbols::dsl::leaf_name)
                .eq(self.leaf_name.clone()),
        ))
    }
    fn derive_has_parent_expr(&self, _vis: &EphVisibility) -> Option<HasParentsBoolExpr> {
        Some(Box::new(
            CONTAINER_SYMBOL_ALIAS
                .field(index_schema::symbols::dsl::leaf_name)
                .eq(self.leaf_name.clone()),
        ))
    }
    fn constrains_derive_has_children(&self) -> bool {
        true
    }

    fn hash_into(&self, h: &mut Sha256) {
        h.update(b"LeafName");
        h.update((self.leaf_name.len() as u32).to_le_bytes());
        h.update(self.leaf_name.as_bytes());
    }

    fn fixes(&self) -> Option<Fixed> {
        Some(Fixed::LeafName(self.leaf_name.clone()))
    }
}

/// Push `c` onto `out`, escaping the three LIKE metacharacters (`\`, `%`,
/// `_`) with a backslash so they match literally when bound to LIKE/ILIKE.
pub(crate) fn push_like_escaped(out: &mut String, c: char) {
    match c {
        '\\' | '%' | '_' => {
            out.push('\\');
            out.push(c);
        }
        _ => out.push(c),
    }
}

/// LIKE-escape a whole string (see [`push_like_escaped`]).
pub(crate) fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        push_like_escaped(&mut out, c);
    }
    out
}

/// One piece of a leaf-name glob pattern.  Separator-free by construction:
/// patterns containing compound separators route to [`FullNameGlobMixin`]
/// instead, so invalid states are unrepresentable here.
#[derive(Debug, Clone, PartialEq)]
pub enum GlobPiece {
    /// A literal run of characters.
    Lit(String),
    /// The '*' glob wildcard: any run of characters, including empty.
    Star,
}

/// GlobNameMixin - filters symbols by a glob pattern over leaf_name.
/// Literals are normalized with the same pipeline as indexed leaf names
/// (see `normalize_leaf_fragment`), so the query side cannot disagree with
/// the index side.
#[derive(Debug, Clone)]
pub struct GlobNameMixin {
    /// LIKE pattern built from pieces: literals normalized and escaped,
    /// Star -> '%'.  Constructor-enforced invariant: always safe to bind.
    sql_pattern: String,
    /// Smart case: true iff any literal contains an uppercase letter.
    case_sensitive: bool,
}

impl GlobNameMixin {
    pub fn new(pieces: &[GlobPiece], dot_is_separator: bool, anchored: bool) -> Self {
        let mut sql_pattern = String::new();
        let mut case_sensitive = false;
        // Collapse adjacent wildcards so semantically identical patterns
        // produce identical SQL (and identical filter hashes).
        let mut last_was_wildcard = false;
        if !anchored {
            sql_pattern.push('%');
            last_was_wildcard = true;
        }
        for piece in pieces {
            match piece {
                GlobPiece::Star => {
                    if !last_was_wildcard {
                        sql_pattern.push('%');
                        last_was_wildcard = true;
                    }
                }
                GlobPiece::Lit(text) => {
                    // Smart case is decided by the characters that actually
                    // participate in matching — normalization may strip an
                    // uppercase char (e.g. non-ASCII) from both sides.
                    let normalized = normalize_leaf_fragment(text, dot_is_separator);
                    case_sensitive |= smart_case_sensitive(&normalized);
                    if !normalized.is_empty() {
                        last_was_wildcard = false;
                    }
                    for c in normalized.chars() {
                        push_like_escaped(&mut sql_pattern, c);
                    }
                }
            }
        }
        if !anchored && !last_was_wildcard {
            sql_pattern.push('%');
        }
        Self {
            sql_pattern,
            case_sensitive,
        }
    }
}

impl FilterLeaf for GlobNameMixin {
    fn current_expr(&self, _vis: &EphVisibility) -> Option<CurrentBoolExpr> {
        let pattern = self.sql_pattern.clone();
        Some(if self.case_sensitive {
            Box::new(index_schema::symbols::dsl::leaf_name.like(pattern))
        } else {
            Box::new(index_schema::symbols::dsl::leaf_name.ilike(pattern))
        })
    }

    // The derive channels (roadmap unit L2c), on the neighbour's leaf name.
    fn derive_child_expr(&self, _vis: &EphVisibility) -> Option<ChildrenBoolExpr> {
        let pattern = self.sql_pattern.clone();
        Some(if self.case_sensitive {
            Box::new(index_schema::symbols::dsl::leaf_name.like(pattern))
        } else {
            Box::new(index_schema::symbols::dsl::leaf_name.ilike(pattern))
        })
    }
    fn derive_parent_expr(&self, _vis: &EphVisibility) -> Option<ParentsBoolExpr> {
        let column = PARENT_SYMBOLS_ALIAS.field(index_schema::symbols::dsl::leaf_name);
        let pattern = self.sql_pattern.clone();
        Some(if self.case_sensitive {
            Box::new(column.like(pattern))
        } else {
            Box::new(column.ilike(pattern))
        })
    }
    fn derive_has_child_expr(&self, _vis: &EphVisibility) -> Option<HasChildrenBoolExpr> {
        let column = CONTAINED_SYMBOL_ALIAS.field(index_schema::symbols::dsl::leaf_name);
        let pattern = self.sql_pattern.clone();
        Some(if self.case_sensitive {
            Box::new(column.like(pattern))
        } else {
            Box::new(column.ilike(pattern))
        })
    }
    fn derive_has_parent_expr(&self, _vis: &EphVisibility) -> Option<HasParentsBoolExpr> {
        let column = CONTAINER_SYMBOL_ALIAS.field(index_schema::symbols::dsl::leaf_name);
        let pattern = self.sql_pattern.clone();
        Some(if self.case_sensitive {
            Box::new(column.like(pattern))
        } else {
            Box::new(column.ilike(pattern))
        })
    }
    fn constrains_derive_has_children(&self) -> bool {
        true
    }

    fn hash_into(&self, h: &mut Sha256) {
        h.update(b"GlobName");
        h.update((self.sql_pattern.len() as u32).to_le_bytes());
        h.update(self.sql_pattern.as_bytes());
        h.update([self.case_sensitive as u8]);
    }
}

/// FullNameGlobMixin - glob over the full symbols.name column.  Used for
/// patterns mixing wildcards with compound separators and for absolute-path
/// globs: literals match the raw stored name verbatim (no normalization),
/// '*' becomes '%'.  The pattern is anchored — the whole name must match;
/// "contains" is expressed with explicit wildcards (g"*foo*").
#[derive(Debug, Clone)]
pub struct FullNameGlobMixin {
    sql_pattern: String,
    case_sensitive: bool,
}

impl FullNameGlobMixin {
    pub fn new(pattern: &str) -> Self {
        let mut sql_pattern = String::with_capacity(pattern.len());
        // Collapse adjacent wildcards so semantically identical patterns
        // produce identical SQL (and identical filter hashes).
        let mut last_was_wildcard = false;
        for c in pattern.chars() {
            if c == '*' {
                if !last_was_wildcard {
                    sql_pattern.push('%');
                    last_was_wildcard = true;
                }
            } else {
                push_like_escaped(&mut sql_pattern, c);
                last_was_wildcard = false;
            }
        }
        Self {
            sql_pattern,
            case_sensitive: smart_case_sensitive(pattern),
        }
    }
}

impl FilterLeaf for FullNameGlobMixin {
    fn current_expr(&self, _vis: &EphVisibility) -> Option<CurrentBoolExpr> {
        let pattern = self.sql_pattern.clone();
        Some(if self.case_sensitive {
            Box::new(index_schema::symbols::dsl::name.like(pattern))
        } else {
            Box::new(index_schema::symbols::dsl::name.ilike(pattern))
        })
    }

    // The derive channels (roadmap unit L2c), on the neighbour's full name.
    fn derive_child_expr(&self, _vis: &EphVisibility) -> Option<ChildrenBoolExpr> {
        let pattern = self.sql_pattern.clone();
        Some(if self.case_sensitive {
            Box::new(index_schema::symbols::dsl::name.like(pattern))
        } else {
            Box::new(index_schema::symbols::dsl::name.ilike(pattern))
        })
    }
    fn derive_parent_expr(&self, _vis: &EphVisibility) -> Option<ParentsBoolExpr> {
        let column = PARENT_SYMBOLS_ALIAS.field(index_schema::symbols::dsl::name);
        let pattern = self.sql_pattern.clone();
        Some(if self.case_sensitive {
            Box::new(column.like(pattern))
        } else {
            Box::new(column.ilike(pattern))
        })
    }
    fn derive_has_child_expr(&self, _vis: &EphVisibility) -> Option<HasChildrenBoolExpr> {
        let column = CONTAINED_SYMBOL_ALIAS.field(index_schema::symbols::dsl::name);
        let pattern = self.sql_pattern.clone();
        Some(if self.case_sensitive {
            Box::new(column.like(pattern))
        } else {
            Box::new(column.ilike(pattern))
        })
    }
    fn derive_has_parent_expr(&self, _vis: &EphVisibility) -> Option<HasParentsBoolExpr> {
        let column = CONTAINER_SYMBOL_ALIAS.field(index_schema::symbols::dsl::name);
        let pattern = self.sql_pattern.clone();
        Some(if self.case_sensitive {
            Box::new(column.like(pattern))
        } else {
            Box::new(column.ilike(pattern))
        })
    }
    fn constrains_derive_has_children(&self) -> bool {
        true
    }

    fn hash_into(&self, h: &mut Sha256) {
        h.update(b"FullNameGlob");
        h.update((self.sql_pattern.len() as u32).to_le_bytes());
        h.update(self.sql_pattern.as_bytes());
        h.update([self.case_sensitive as u8]);
    }
}

/// ExactNameMixin - filters symbols by exact name match.
#[derive(Debug, Clone)]
pub struct ExactNameMixin {
    name: String,
}

impl ExactNameMixin {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
        }
    }
}

impl FilterLeaf for ExactNameMixin {
    fn current_expr(&self, _vis: &EphVisibility) -> Option<CurrentBoolExpr> {
        Some(Box::new(
            index_schema::symbols::dsl::name.eq(self.name.clone()),
        ))
    }

    fn derive_child_expr(&self, _vis: &EphVisibility) -> Option<ChildrenBoolExpr> {
        Some(Box::new(
            index_schema::symbols::dsl::name.eq(self.name.clone()),
        ))
    }
    fn derive_parent_expr(&self, _vis: &EphVisibility) -> Option<ParentsBoolExpr> {
        Some(Box::new(
            PARENT_SYMBOLS_ALIAS
                .field(index_schema::symbols::dsl::name)
                .eq(self.name.clone()),
        ))
    }
    fn derive_has_child_expr(&self, _vis: &EphVisibility) -> Option<HasChildrenBoolExpr> {
        Some(Box::new(
            CONTAINED_SYMBOL_ALIAS
                .field(index_schema::symbols::dsl::name)
                .eq(self.name.clone()),
        ))
    }
    fn derive_has_parent_expr(&self, _vis: &EphVisibility) -> Option<HasParentsBoolExpr> {
        Some(Box::new(
            CONTAINER_SYMBOL_ALIAS
                .field(index_schema::symbols::dsl::name)
                .eq(self.name.clone()),
        ))
    }
    fn constrains_derive_has_children(&self) -> bool {
        true
    }

    fn hash_into(&self, h: &mut Sha256) {
        h.update(b"ExactName");
        h.update((self.name.len() as u32).to_le_bytes());
        h.update(self.name.as_bytes());
    }

    fn fixes(&self) -> Option<Fixed> {
        Some(Fixed::FullName(self.name.clone()))
    }
}

#[derive(Debug, Clone)]
pub struct SymbolInstanceIdMixin {
    instance_ids: Vec<SymbolInstanceId>,
}

impl SymbolInstanceIdMixin {
    pub fn new(ids: &[SymbolInstanceId]) -> Self {
        // Canonical binds (sorted, deduped): id lists arrive in selection
        // order, which varies run to run — and the
        // SQL cache keys on rendered binds, so a non-canonical list turns
        // every re-read into a cache miss.  IN-list order is semantically
        // irrelevant; canonicalising here covers every caller.
        Self {
            instance_ids: crate::db_diesel::canonical_ids(ids.iter().copied()),
        }
    }
}

impl FilterLeaf for SymbolInstanceIdMixin {
    fn current_expr(&self, _vis: &EphVisibility) -> Option<CurrentBoolExpr> {
        Some(Box::new(
            index_schema::symbol_instances::dsl::id.eq_any(self.instance_ids.clone()),
        ))
    }

    fn hash_into(&self, h: &mut Sha256) {
        h.update(b"SymbolInstanceId");
        h.update((self.instance_ids.len() as u32).to_le_bytes());
        for id in &self.instance_ids {
            h.update(id.get().to_le_bytes());
        }
    }
}

/// THE ROWS A LABEL USE STANDS FOR (`DECISIONS.md` §4h, "A label use stands
/// for instances; `symbol` widens it"; units U4b, M3): the row is one the
/// label holds.  The engine writes it, never a statement's words.  A label
/// holds what its statements stood for and ended with, each kept row's
/// THING whole: the row itself, every place of a container (a row of type
/// `Containment` of its symbol), every row of a symbol a statement that says
/// `symbol` ended with.  A use that says `symbol` stands for the symbols of
/// all of those, every row of them ([`LabelRowsMixin::of_symbols`]).
///
/// One test on the instance row, whichever of the three it holds: the row's
/// id is one of `instances`, its symbol one of `symbols`, or it is a
/// `Containment` row of one of `places_of`; the empty lists are left out of
/// the SQL.  It narrows the row a read selects (`current_expr`) and nothing
/// else: the read's own visibility condition on every layered table stays.
/// It is written only into a statement's own read and into its predicate in
/// a compiled core's read, never into a derive, so it has no derive
/// channel.
#[derive(Debug, Clone)]
pub struct LabelRowsMixin {
    instances: Vec<SymbolInstanceId>,
    symbols: Vec<SymbolId>,
    places_of: Vec<SymbolId>,
}

impl LabelRowsMixin {
    /// The rows `instances`, every row of `symbols`, and every place of the
    /// containers `places_of`.
    pub fn new(
        instances: &[SymbolInstanceId],
        symbols: &[SymbolId],
        places_of: &[SymbolId],
    ) -> Self {
        // Canonical binds (sorted, deduped): the SQL cache keys on them.
        Self {
            instances: crate::db_diesel::canonical_ids(instances.iter().copied()),
            symbols: crate::db_diesel::canonical_ids(symbols.iter().copied()),
            places_of: crate::db_diesel::canonical_ids(places_of.iter().copied()),
        }
    }

    /// Every row of `symbols`: what a use that says `symbol` stands for.
    pub fn of_symbols(symbols: &[SymbolId]) -> Self {
        Self::new(&[], symbols, &[])
    }
}

impl FilterLeaf for LabelRowsMixin {
    fn current_expr(&self, _vis: &EphVisibility) -> Option<CurrentBoolExpr> {
        use index_schema::symbol_instances::dsl as si;
        use index_schema::symbols::dsl as sy;
        // A symbol is tested on both tables: alone, the planner starts from
        // `symbols` by its key (the test on `symbol_instances.symbol` alone
        // read a merged name of 1,001 rows in 13.6 ms against 3.3 ms on the
        // dev database); under OR with instance ids, the test on
        // `symbol_instances` makes every arm an index of that one table (a
        // BitmapOr, 4.9 ms; with `symbols.id` alone the OR spans two tables
        // and the read was a sequential scan, 1.8 s).
        let of_symbols = |ids: &[SymbolId]| {
            sy::id
                .eq_any(ids.to_vec())
                .and(si::symbol.eq_any(ids.to_vec()))
        };
        let mut terms: Vec<CurrentBoolExpr> = Vec::new();
        if !self.instances.is_empty() {
            terms.push(Box::new(si::id.eq_any(self.instances.clone())));
        }
        if !self.symbols.is_empty() {
            terms.push(Box::new(of_symbols(&self.symbols)));
        }
        if !self.places_of.is_empty() {
            terms.push(Box::new(of_symbols(&self.places_of).and(
                si::instance_type.eq(crate::symbols::InstanceType::Containment as i32),
            )));
        }
        // A label that holds nothing selects nothing.
        let mut terms = terms.into_iter();
        let first = terms
            .next()
            .unwrap_or_else(|| Box::new(diesel::dsl::sql::<Bool>("FALSE")));
        Some(terms.fold(first, |so_far, term| Box::new(so_far.or(term))))
    }

    fn hash_into(&self, h: &mut Sha256) {
        h.update(b"LabelRows");
        for (tag, ids) in [
            (
                b'i',
                self.instances
                    .iter()
                    .map(|id| id.get())
                    .collect::<Vec<i64>>(),
            ),
            (b's', self.symbols.iter().map(|id| id.0).collect()),
            (b'p', self.places_of.iter().map(|id| id.0).collect()),
        ] {
            h.update([tag]);
            h.update((ids.len() as u32).to_le_bytes());
            for id in ids {
                h.update(id.to_le_bytes());
            }
        }
    }
}

/// THE ROWS OF THE SYMBOLS A STATEMENT'S OWN READ KEPT (unit U2b): the
/// row's symbol is one of these.  The engine writes it, never a statement's
/// words: the symbols step of the read ([`crate::db_diesel::Index`]'s
/// `kept_symbols`) chose them among the rows the words select, and the rows
/// step reads every row of them that passes the words, to the row budget.
///
/// Written `symbols.id IN (SELECT unnest($ids))`, so the planner drives the
/// read from the ids.  `symbols.id = ANY($ids)` was estimated at the length
/// of the array and lost to the words' own index: `g"*_init"`'s 1,001
/// symbols read through the trigram index of every `*_init` name (35,346
/// rows rechecked, 140 ms on the kernel), where the ids drive it in 7 ms.
/// It narrows the row a read selects (`current_expr`) and nothing else: the
/// read's own visibility condition on every layered table stays.  Written
/// only into a statement's own read, never into a derive.
#[derive(Debug, Clone)]
pub struct KeptSymbolsMixin {
    symbols: Vec<SymbolId>,
}

impl KeptSymbolsMixin {
    pub fn new(symbols: &[SymbolId]) -> Self {
        // Canonical binds (sorted, deduped): the SQL cache keys on them.
        Self {
            symbols: crate::db_diesel::canonical_ids(symbols.iter().copied()),
        }
    }
}

impl FilterLeaf for KeptSymbolsMixin {
    fn current_expr(&self, _vis: &EphVisibility) -> Option<CurrentBoolExpr> {
        Some(Box::new(
            EphSqlFragment::<Bool>::builder()
                .sql("\"index\".\"symbols\".\"id\" IN (SELECT unnest(")
                .bind_symbols(self.symbols.clone())
                .sql("))")
                .build(),
        ))
    }

    fn hash_into(&self, h: &mut Sha256) {
        h.update(b"KeptSymbols");
        h.update((self.symbols.len() as u32).to_le_bytes());
        for id in &self.symbols {
            h.update(id.0.to_le_bytes());
        }
    }
}

/// THE ROWS OF A MATERIALISED SOURCE'S LAYER (unit C3): the instance is in
/// one of these ephemeral layers, the ones a `search(…)`, `loc(…)` or
/// `layer { … }` statement made in phase M.  The engine writes it, never a
/// statement's words: it is the test that makes a read the "read of the
/// layer's rows" (the rows `Index::get_eph_instance_ids_for_layers` lists),
/// addressed by the layer's ids, so a large layer is never bound as an
/// array of instance ids.  It narrows the row a read selects and nothing
/// else: the read's own visibility condition on every layered table stays
/// (`EphVisibility`), and these layers are in it.
#[derive(Debug, Clone)]
pub struct InstanceLayerMixin {
    layers: Vec<i64>,
}

impl InstanceLayerMixin {
    pub fn new(layers: &[i64]) -> Self {
        // Canonical binds (sorted, deduped): the SQL cache keys on them.
        let mut layers = layers.to_vec();
        layers.sort_unstable();
        layers.dedup();
        Self { layers }
    }
}

impl FilterLeaf for InstanceLayerMixin {
    fn current_expr(&self, _vis: &EphVisibility) -> Option<CurrentBoolExpr> {
        Some(Box::new(
            index_schema::symbol_instances::dsl::layer.eq_any(self.layers.clone()),
        ))
    }

    fn hash_into(&self, h: &mut Sha256) {
        h.update(b"InstanceLayer");
        h.update((self.layers.len() as u32).to_le_bytes());
        for layer in &self.layers {
            h.update(layer.to_le_bytes());
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProjectFilterMixin {
    project_name: String,
}

impl ProjectFilterMixin {
    pub fn new(project_name: &str) -> Self {
        Self {
            project_name: project_name.to_string(),
        }
    }
}

impl FilterLeaf for ProjectFilterMixin {
    fn current_expr(&self, _vis: &EphVisibility) -> Option<CurrentBoolExpr> {
        Some(Box::new(
            index_schema::projects::dsl::project_name.eq(self.project_name.clone()),
        ))
    }

    // The derive channels (roadmap unit L2c): the neighbour symbol's
    // project, as `project_id = $id`, the id of the visible project of that
    // name ([`EphVisibility::project_id`]), and `FALSE` when no visible
    // project has the name (no row a read can see is in it).
    //
    // THE ID IS BOUND, NOT LOOKED UP IN SQL, for the plan.  Written as
    // `project_id IN (SELECT id FROM projects WHERE project_name = $name)`,
    // the planner turned the semi-join into a join that starts from
    // `projects` and walked `symbols_project_type_leafname_idx` over every
    // symbol of the project with the statement's type: the containers read
    // of `data { "mutex" }` read 522,713 linux data symbols to return 3 rows
    // (983 ms; 10 ms driven from the child ids).  As a filter against a
    // scalar subquery (`IS NOT DISTINCT FROM (SELECT …)`) it was no longer an
    // access path, but its value was unknown when the plan was made, so the
    // planner took one project for a seventh of the rows when linux is most
    // of them, and the complement read of the same query drove from
    // `symbols_type_idx` (114 ms -> 380 ms).  A bound id is estimated from
    // the column's statistics, as `current` estimates the project's name.
    fn derive_child_expr(&self, vis: &EphVisibility) -> Option<ChildrenBoolExpr> {
        Some(match vis.project_id(&self.project_name) {
            Some(id) => Box::new(index_schema::symbols::dsl::project_id.eq(id)),
            None => Box::new(OwnedSql::<Bool>::new("FALSE".into())),
        })
    }
    fn derive_parent_expr(&self, vis: &EphVisibility) -> Option<ParentsBoolExpr> {
        Some(match vis.project_id(&self.project_name) {
            Some(id) => Box::new(
                PARENT_SYMBOLS_ALIAS
                    .field(index_schema::symbols::dsl::project_id)
                    .eq(id),
            ),
            None => Box::new(OwnedSql::<Bool>::new("FALSE".into())),
        })
    }
    fn derive_has_child_expr(&self, vis: &EphVisibility) -> Option<HasChildrenBoolExpr> {
        Some(match vis.project_id(&self.project_name) {
            Some(id) => Box::new(
                CONTAINED_SYMBOL_ALIAS
                    .field(index_schema::symbols::dsl::project_id)
                    .eq(id),
            ),
            None => Box::new(OwnedSql::<Bool>::new("FALSE".into())),
        })
    }
    fn derive_has_parent_expr(&self, vis: &EphVisibility) -> Option<HasParentsBoolExpr> {
        Some(match vis.project_id(&self.project_name) {
            Some(id) => Box::new(
                CONTAINER_SYMBOL_ALIAS
                    .field(index_schema::symbols::dsl::project_id)
                    .eq(id),
            ),
            None => Box::new(OwnedSql::<Bool>::new("FALSE".into())),
        })
    }
    fn constrains_derive_has_children(&self) -> bool {
        true
    }

    /// Object-level constraint: restrict to objects belonging to a project whose
    /// `project_name` matches.  Encoded as `objects.project_id IN (SELECT id FROM
    /// projects WHERE project_name = $name)` so the resulting expression lives
    /// on the `objects` table alone and can be embedded in queries that don't
    /// otherwise join `projects` (notably `search()`'s content scan).
    fn objects_expr(&self) -> Option<ObjectsBoolExpr> {
        Some(Box::new(
            index_schema::objects::dsl::project_id.eq_any(
                index_schema::projects::dsl::projects
                    .select(index_schema::projects::dsl::id)
                    .filter(
                        index_schema::projects::dsl::project_name.eq(self.project_name.clone()),
                    ),
            ),
        ))
    }

    fn hash_into(&self, h: &mut Sha256) {
        h.update(b"Project");
        h.update((self.project_name.len() as u32).to_le_bytes());
        h.update(self.project_name.as_bytes());
    }

    fn fixes(&self) -> Option<Fixed> {
        Some(Fixed::Project(self.project_name.clone()))
    }
}

/// How far a scope reaches into the containment tree.
///
/// All three are the same DFS-interval range scan with one extra equality;
/// none of them recurses and none of them needs an anti-join.  The interval
/// itself (`parent.dfs_enter < child.dfs_enter < parent.dfs_exit`) comes from
/// the base query, so these only say WHICH descendants count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraversalMode {
    /// `nested` — exactly one structural level down, folding ignored.
    /// The only reader of `nesting_level`.
    Nested,
    /// The default — every descendant whose SYMBOL is not folded.  Depth
    /// plays no part: module, directory, file, function and whatever a macro
    /// generated inside it are all reached through, and what is left out is
    /// left out for what it is, not for where it sits.
    Unfolded,
    /// `unnest` — every descendant, folded or not.
    Unnest,
}

/// SymbolTypeMixin - filters symbols by type ID.
#[derive(Debug, Clone)]
pub struct SymbolTypeMixin {
    symbol_type_id: i32,
}

impl SymbolTypeMixin {
    pub fn new(symbol_type_id: i32) -> Self {
        Self { symbol_type_id }
    }
}

impl FilterLeaf for SymbolTypeMixin {
    fn current_expr(&self, _vis: &EphVisibility) -> Option<CurrentBoolExpr> {
        Some(Box::new(
            index_schema::symbols::dsl::symbol_type.eq(self.symbol_type_id),
        ))
    }

    fn derive_child_expr(&self, _vis: &EphVisibility) -> Option<ChildrenBoolExpr> {
        Some(Box::new(
            index_schema::symbols::dsl::symbol_type.eq(self.symbol_type_id),
        ))
    }
    fn derive_parent_expr(&self, _vis: &EphVisibility) -> Option<ParentsBoolExpr> {
        Some(Box::new(
            PARENT_SYMBOLS_ALIAS
                .field(index_schema::symbols::dsl::symbol_type)
                .eq(self.symbol_type_id),
        ))
    }
    fn derive_has_child_expr(&self, _vis: &EphVisibility) -> Option<HasChildrenBoolExpr> {
        Some(Box::new(
            CONTAINED_SYMBOL_ALIAS
                .field(index_schema::symbols::dsl::symbol_type)
                .eq(self.symbol_type_id),
        ))
    }
    fn derive_has_parent_expr(&self, _vis: &EphVisibility) -> Option<HasParentsBoolExpr> {
        Some(Box::new(
            CONTAINER_SYMBOL_ALIAS
                .field(index_schema::symbols::dsl::symbol_type)
                .eq(self.symbol_type_id),
        ))
    }
    fn constrains_derive_has_children(&self) -> bool {
        true
    }

    fn hash_into(&self, h: &mut Sha256) {
        h.update(b"SymbolType");
        h.update(self.symbol_type_id.to_le_bytes());
    }

    fn fixes(&self) -> Option<Fixed> {
        Some(Fixed::SymbolType(vec![self.symbol_type_id]))
    }
}

/// DefaultSymbolTypeMixin - filters symbols by multiple type IDs (OR condition).
#[derive(Debug, Clone)]
pub struct DefaultSymbolTypeMixin {
    symbol_type_ids: Vec<i32>,
}

impl DefaultSymbolTypeMixin {
    pub fn new(symbol_type_ids: Vec<i32>) -> Self {
        Self { symbol_type_ids }
    }
}

impl FilterLeaf for DefaultSymbolTypeMixin {
    fn current_expr(&self, _vis: &EphVisibility) -> Option<CurrentBoolExpr> {
        Some(Box::new(
            index_schema::symbols::dsl::symbol_type.eq_any(self.symbol_type_ids.clone()),
        ))
    }

    fn derive_child_expr(&self, _vis: &EphVisibility) -> Option<ChildrenBoolExpr> {
        Some(Box::new(
            index_schema::symbols::dsl::symbol_type.eq_any(self.symbol_type_ids.clone()),
        ))
    }
    fn derive_parent_expr(&self, _vis: &EphVisibility) -> Option<ParentsBoolExpr> {
        Some(Box::new(
            PARENT_SYMBOLS_ALIAS
                .field(index_schema::symbols::dsl::symbol_type)
                .eq_any(self.symbol_type_ids.clone()),
        ))
    }
    fn derive_has_child_expr(&self, _vis: &EphVisibility) -> Option<HasChildrenBoolExpr> {
        Some(Box::new(
            CONTAINED_SYMBOL_ALIAS
                .field(index_schema::symbols::dsl::symbol_type)
                .eq_any(self.symbol_type_ids.clone()),
        ))
    }
    fn derive_has_parent_expr(&self, _vis: &EphVisibility) -> Option<HasParentsBoolExpr> {
        Some(Box::new(
            CONTAINER_SYMBOL_ALIAS
                .field(index_schema::symbols::dsl::symbol_type)
                .eq_any(self.symbol_type_ids.clone()),
        ))
    }
    fn constrains_derive_has_children(&self) -> bool {
        true
    }

    fn hash_into(&self, h: &mut Sha256) {
        h.update(b"DefaultSymbolType");
        h.update((self.symbol_type_ids.len() as u32).to_le_bytes());
        for id in &self.symbol_type_ids {
            h.update(id.to_le_bytes());
        }
    }

    fn fixes(&self) -> Option<Fixed> {
        Some(Fixed::SymbolType(self.symbol_type_ids.clone()))
    }
}

/// PackageDescendantLeaf — matches descendants of a package path (excluding exact match):
/// `package("fmt")`, and under `not` / `hide(…)` a package exclusion.
#[derive(Debug, Clone)]
pub struct PackageDescendantLeaf {
    base_path: String,
}

impl PackageDescendantLeaf {
    pub fn new(package: &str) -> Option<Self> {
        let path = symbol_name_to_path(package);
        if path == "unknown" {
            None
        } else {
            Some(Self { base_path: path })
        }
    }
}

impl PackageDescendantLeaf {
    /// "Descendants only, not the exact match", on `column` (a symbol's
    /// `symbol_path`, qualified by its table or alias).  The path is
    /// sanitised by `symbol_name_to_path`.
    fn below_sql(&self, column: &str) -> String {
        format!(
            "( '{base}'::ltree @> {column} ) AND ({column} <> '{base}')",
            base = self.base_path
        )
    }
}

impl FilterLeaf for PackageDescendantLeaf {
    fn current_expr(&self, _vis: &EphVisibility) -> Option<CurrentBoolExpr> {
        Some(Box::new(OwnedSql::<Bool>::new(
            self.below_sql("symbols.symbol_path"),
        )))
    }

    // The derive channels (roadmap unit L2c), on the neighbour's path.
    fn derive_child_expr(&self, _vis: &EphVisibility) -> Option<ChildrenBoolExpr> {
        Some(Box::new(OwnedSql::<Bool>::new(
            self.below_sql("symbols.symbol_path"),
        )))
    }
    fn derive_parent_expr(&self, _vis: &EphVisibility) -> Option<ParentsBoolExpr> {
        Some(Box::new(OwnedSql::<Bool>::new(
            self.below_sql("parent_symbols.symbol_path"),
        )))
    }
    fn derive_has_child_expr(&self, _vis: &EphVisibility) -> Option<HasChildrenBoolExpr> {
        Some(Box::new(OwnedSql::<Bool>::new(
            self.below_sql("contained_symbols.symbol_path"),
        )))
    }
    fn derive_has_parent_expr(&self, _vis: &EphVisibility) -> Option<HasParentsBoolExpr> {
        Some(Box::new(OwnedSql::<Bool>::new(
            self.below_sql("container_symbols.symbol_path"),
        )))
    }
    fn constrains_derive_has_children(&self) -> bool {
        true
    }

    fn hash_into(&self, h: &mut Sha256) {
        h.update(b"PackageDescendant");
        h.update((self.base_path.len() as u32).to_le_bytes());
        h.update(self.base_path.as_bytes());
    }

    fn fixes(&self) -> Option<Fixed> {
        Some(Fixed::Under(self.base_path.clone()))
    }
}

/// Symbol type constants
pub const SYMBOL_TYPE_FUNCTION: i32 = 1;
pub const SYMBOL_TYPE_FILE: i32 = 2;
pub const SYMBOL_TYPE_MODULE: i32 = 3;
pub const SYMBOL_TYPE_DIRECTORY: i32 = 4;
pub const SYMBOL_TYPE_TYPE: i32 = 5;
pub const SYMBOL_TYPE_DATA: i32 = 6;
pub const SYMBOL_TYPE_MACRO: i32 = 7;
pub const SYMBOL_TYPE_FIELD: i32 = 8;
/// Content-anchored symbol — emitted by verbs that materialise a byte range in
/// source content rather than a real language-level symbol (loc, search).
pub const SYMBOL_TYPE_CONTENT: i32 = 9;

/// Instance type constants
pub const INSTANCE_TYPE_DEFINITION: i32 = 1;
pub const INSTANCE_TYPE_DECLARATION: i32 = 2;
pub const INSTANCE_TYPE_EXPANSION: i32 = 3;
pub const INSTANCE_TYPE_SENTINEL: i32 = 4;
pub const INSTANCE_TYPE_CONTAINMENT: i32 = 5;
pub const INSTANCE_TYPE_SOURCE: i32 = 6;
pub const INSTANCE_TYPE_HEADER: i32 = 7;
pub const INSTANCE_TYPE_BUILD: i32 = 8;
pub const INSTANCE_TYPE_FILE: i32 = 9;
pub const INSTANCE_TYPE_DOCUMENTATION: i32 = 10;

#[cfg(test)]
mod tests {
    use super::*;

    fn lit(s: &str) -> GlobPiece {
        GlobPiece::Lit(s.to_string())
    }

    #[test]
    fn glob_translates_wildcards_to_percent() {
        let mixin = GlobNameMixin::new(
            &[
                GlobPiece::Star,
                lit("func"),
                GlobPiece::Star,
                lit("bar"),
                GlobPiece::Star,
            ],
            true,
            true,
        );
        assert_eq!(mixin.sql_pattern, "%func%bar%");
    }

    #[test]
    fn glob_normalizes_literals_like_indexed_leaf_names() {
        // '-' and other stripped chars are removed at index time; the glob
        // literal must go through the same pipeline or it can never match.
        let mixin = GlobNameMixin::new(&[lit("my-app"), GlobPiece::Star], false, true);
        assert_eq!(mixin.sql_pattern, "myapp%");

        let mixin = GlobNameMixin::new(&[lit("O'Brien"), GlobPiece::Star], true, true);
        assert_eq!(mixin.sql_pattern, "OBrien%");

        // '_' survives normalization and is LIKE-escaped.
        let mixin = GlobNameMixin::new(&[lit("do_run")], true, true);
        assert_eq!(mixin.sql_pattern, r"do\_run");
    }

    #[test]
    fn glob_dot_matches_normalized_underscore_for_files() {
        // askld folds Separator('.') into a literal "." for files/dirs.
        let mixin = GlobNameMixin::new(&[GlobPiece::Star, lit("."), lit("go")], false, true);
        assert_eq!(mixin.sql_pattern, r"%\_go");
    }

    #[test]
    fn glob_unanchored_wraps_and_collapses_wildcards() {
        // match="contains" (anchored = false) wraps in implicit wildcards,
        // and adjacent wildcards collapse so the pattern stays minimal.
        let mixin = GlobNameMixin::new(&[lit("run")], true, false);
        assert_eq!(mixin.sql_pattern, "%run%");

        // A leading '*' next to the implicit prefix '%' must not double up.
        let mixin = GlobNameMixin::new(&[GlobPiece::Star, lit("run")], true, false);
        assert_eq!(mixin.sql_pattern, "%run%");
    }

    #[test]
    fn glob_smart_case_uses_normalized_literal() {
        let sensitive = GlobNameMixin::new(&[lit("Foo"), GlobPiece::Star], true, true);
        assert!(sensitive.case_sensitive);

        let insensitive = GlobNameMixin::new(&[lit("foo"), GlobPiece::Star], true, true);
        assert!(!insensitive.case_sensitive);

        // An uppercase character stripped by normalization (non-ASCII) must
        // not force case-sensitivity on the surviving lowercase pattern.
        let mixin = GlobNameMixin::new(&[lit("Öfoo"), GlobPiece::Star], true, true);
        assert_eq!(mixin.sql_pattern, "foo%");
        assert!(!mixin.case_sensitive);
    }

    #[test]
    fn glob_hash_distinct_from_leaf_name() {
        let mut glob_hash = Sha256::new();
        GlobNameMixin::new(&[lit("foo")], true, true).hash_into(&mut glob_hash);

        let mut leaf_hash = Sha256::new();
        LeafNameMixin::new("foo", true).hash_into(&mut leaf_hash);

        assert_ne!(glob_hash.finalize(), leaf_hash.finalize());
    }

    #[test]
    fn full_name_glob_is_anchored() {
        // Anchored: no implicit surrounding wildcards. A trailing '*'
        // becomes a trailing '%'; a name lacking it must not match.
        let mixin = FullNameGlobMixin::new("fmt.Print*");
        assert_eq!(mixin.sql_pattern, "fmt.Print%");
        assert!(mixin.case_sensitive);

        // Literals match the raw stored name verbatim — '(' passes through,
        // '*' is a wildcard, so a pasted Go name still matches its source.
        let mixin = FullNameGlobMixin::new("(*Kubelet).Run");
        assert_eq!(mixin.sql_pattern, "(%Kubelet).Run");
    }

    #[test]
    fn full_name_glob_collapses_and_escapes() {
        // Adjacent wildcards collapse; LIKE metacharacters are escaped.
        let mixin = FullNameGlobMixin::new(r"*50%_\done*");
        assert_eq!(mixin.sql_pattern, r"%50\%\_\\done%");
    }

    #[test]
    fn full_name_glob_hash_distinct_from_leaf_glob() {
        let mut full_hash = Sha256::new();
        FullNameGlobMixin::new("foo").hash_into(&mut full_hash);

        let mut leaf_hash = Sha256::new();
        GlobNameMixin::new(&[lit("foo")], true, true).hash_into(&mut leaf_hash);

        assert_ne!(full_hash.finalize(), leaf_hash.finalize());
    }

    // ---- CompoundNameMixin: token pre-filter + demoted lquery -------------

    #[test]
    fn compound_name_carries_the_lquerys_own_tokens() {
        // Tokens and lquery must describe the same labels; taking them from
        // one tokenisation is what guarantees the pre-filter stays a superset
        // of the pattern.
        let mixin = CompoundNameMixin::new("qaic_bo.dbc");
        assert_eq!(mixin.tokens, vec!["qaic_bo", "dbc"]);
        assert_eq!(mixin.lquery.as_deref(), Some("*.qaic_bo.*.dbc.*"));

        // dot_is_separator = false folds '.' into '_' BEFORE splitting, so a
        // caller that re-tokenised the raw name here would disagree.
        let file = CompoundNameMixin::with_options("src/main.go", false, false);
        assert_eq!(file.tokens, vec!["src", "main_go"]);
        assert_eq!(file.lquery.as_deref(), Some("*.src.*.main_go.*"));
    }

    #[test]
    fn compound_name_emits_containment_and_demoted_lquery() {
        let mixin = CompoundNameMixin::new("qaic_bo.dbc");

        // The access path: a containment the symbols_path_tokens_gin
        // expression index can answer.  Must match the indexed expression
        // `string_to_array(symbol_path::text, '.')` exactly.
        assert_eq!(
            path_tokens_contains_sql("symbols.symbol_path", &mixin.tokens),
            "string_to_array(symbols.symbol_path::text, '.') \
             @> ARRAY['qaic_bo','dbc']::text[]",
        );

        // The recheck: cast away from the GiST-indexed column on purpose.
        // A bare `symbols.symbol_path ~ ...` here means the planner can
        // BitmapAnd the 1.5 GB index walk back in.
        let sql = ltree_filter_sql("symbols.symbol_path", mixin.lquery.as_ref().unwrap());
        assert_eq!(
            sql,
            "(symbols.symbol_path::text)::ltree ~ '*.qaic_bo.*.dbc.*'::lquery"
        );
        assert!(!sql.starts_with("symbols.symbol_path ~"));
    }

    #[test]
    fn compound_name_single_token_still_pre_filters() {
        // CompoundNameMixin is constructed with single-token names too (see
        // symbols_test.rs); containment on one label is still sound and still
        // beats a full index walk.
        let mixin = CompoundNameMixin::new("kubelet");
        assert_eq!(mixin.tokens, vec!["kubelet"]);
        assert_eq!(
            path_tokens_contains_sql("symbols.symbol_path", &mixin.tokens),
            "string_to_array(symbols.symbol_path::text, '.') @> ARRAY['kubelet']::text[]"
        );
    }

    #[test]
    fn compound_name_tokens_are_sql_safe() {
        // Every character that could escape the interpolated literal is
        // stripped or split on by normalize_symbol_tokens.  If this ever
        // fails, path_tokens_contains_sql is an injection point.
        let mixin = CompoundNameMixin::new("foo-bar.b'az;--.qu(ux)");
        assert!(!mixin.tokens.is_empty());
        for t in &mixin.tokens {
            assert!(
                t.chars().all(is_leaf_char),
                "token {t:?} would not be safe to interpolate"
            );
        }
    }

    #[test]
    fn compound_name_hash_tracks_tokens() {
        let mut a = Sha256::new();
        CompoundNameMixin::new("cli.Run").hash_into(&mut a);

        let mut b = Sha256::new();
        CompoundNameMixin::new("Run.cli").hash_into(&mut b);

        // Same token set, different order: different SQL, so different hash.
        assert_ne!(a.finalize(), b.finalize());
    }

    #[test]
    fn compound_name_empty_pattern_emits_nothing() {
        // A name whose every character is stripped yields no tokens and no
        // lquery -- the two must stay in lockstep, or current_expr would emit
        // a containment with no recheck.
        let mixin = CompoundNameMixin::new("-*-");
        assert!(mixin.tokens.is_empty());
        assert!(mixin.lquery.is_none());
    }

    // === One polarity rule for `not` per read channel (roadmap unit L2c) ===

    fn type_leaf() -> CompositeFilter {
        CompositeFilter::leaf(SymbolTypeMixin::new(SYMBOL_TYPE_FUNCTION))
    }

    /// The one node leaf with no expression in the derive channels: what a
    /// statement's words never write (a by-id re-read conjoins it itself).
    fn ids_leaf() -> CompositeFilter {
        CompositeFilter::leaf(SymbolInstanceIdMixin::new(&[SymbolInstanceId::new(1)]))
    }

    /// Whether each of the four derive channels renders `tree`, and whether
    /// the has-children shape probe agrees with its channel.
    fn derive_channels(tree: &CompositeFilter) -> [bool; 4] {
        let eph = EphContext::rooted(vec![]);
        let vis = EphVisibility::combined(&eph);
        let has_children = tree.compose_derive_has_children(&vis).is_some();
        assert_eq!(
            has_children,
            tree.constrains_derive_has_children(),
            "the shape probe agrees with its channel: {tree:?}"
        );
        [
            tree.compose_derive_child(&vis).is_some(),
            tree.compose_derive_parent(&vis).is_some(),
            has_children,
            tree.compose_derive_has_parents(&vis).is_some(),
        ]
    }

    #[test]
    fn under_not_a_test_a_channel_cannot_read_makes_the_whole_not_absent() {
        let eph = EphContext::rooted(vec![]);
        let vis = EphVisibility::combined(&eph);
        let not = |f| CompositeFilter::Not(Box::new(f));

        // Positive: the AND drops what the channel cannot read and keeps
        // the type, a wider pre-read.
        let and = CompositeFilter::And(vec![type_leaf(), ids_leaf()]);
        assert_eq!(derive_channels(&and), [true; 4]);

        // Under `not`, the same AND read as `not func` would leave out every
        // function: the whole `not` is absent instead.
        for tree in [
            not(CompositeFilter::And(vec![type_leaf(), ids_leaf()])),
            not(CompositeFilter::And(vec![ids_leaf(), type_leaf()])),
            // An OR with a child it cannot read is absent already; so is its
            // negation.
            not(CompositeFilter::Or(vec![type_leaf(), ids_leaf()])),
            // Deeper: the inner `not` is absent, so the AND around it is a
            // wider reading, and the outer `not` is absent too.
            not(CompositeFilter::And(vec![
                type_leaf(),
                not(CompositeFilter::And(vec![type_leaf(), ids_leaf()])),
            ])),
            not(not(CompositeFilter::And(vec![type_leaf(), ids_leaf()]))),
        ] {
            assert_eq!(derive_channels(&tree), [false; 4], "{tree:?}");
            // `current` reads every node leaf: nothing changes there.
            assert!(tree.compose_current(&vis).is_some(), "{tree:?}");
        }

        // What the channel reads exactly is negated as before.
        for tree in [
            not(type_leaf()),
            not(CompositeFilter::And(vec![
                type_leaf(),
                CompositeFilter::leaf(LeafNameMixin::new("a", true)),
            ])),
            not(CompositeFilter::Or(vec![])),
            // `not X or B` of a hidden set: exact when both are.
            CompositeFilter::Or(vec![
                not(CompositeFilter::leaf(
                    PackageDescendantLeaf::new("fmt").unwrap(),
                )),
                CompositeFilter::leaf(LeafNameMixin::new("Sprintf", true)),
            ]),
        ] {
            assert_eq!(derive_channels(&tree), [true; 4], "{tree:?}");
        }
        // An AND beside an absent `not` keeps what it reads.
        let beside = CompositeFilter::And(vec![
            type_leaf(),
            not(CompositeFilter::And(vec![type_leaf(), ids_leaf()])),
        ]);
        assert_eq!(derive_channels(&beside), [true; 4]);
    }

    #[test]
    fn the_objects_channel_has_the_same_polarity_rule() {
        let not = |f| CompositeFilter::Not(Box::new(f));
        let project = || CompositeFilter::leaf(ProjectFilterMixin::new("p"));
        let name = || CompositeFilter::leaf(LeafNameMixin::new("a", true));
        assert!(not(project()).compose_objects().is_some());
        assert!(CompositeFilter::And(vec![project(), name()])
            .compose_objects()
            .is_some());
        // `not (project("p") and "a")` is not `not project("p")`.
        assert!(not(CompositeFilter::And(vec![project(), name()]))
            .compose_objects()
            .is_none());
    }

    /// A project test in a derive read binds the visible project's id; a
    /// project no visible root is of matches no row a read can see.
    #[test]
    fn a_project_in_a_derive_read_is_the_visible_projects_id() {
        use crate::db_diesel::selection::RootLayer;
        let eph = EphContext::rooted(vec![RootLayer {
            id: 1000001,
            project_id: 7,
            name: "linux".into(),
            hash: vec![],
        }]);
        let vis = EphVisibility::combined(&eph);
        let render = |name: &str| {
            let expr = ProjectFilterMixin::new(name)
                .derive_parent_expr(&vis)
                .expect("a project has a derive expression");
            diesel::debug_query::<Pg, _>(&expr).to_string()
        };
        let linux = render("linux");
        assert!(
            linux.contains(r#""parent_symbols"."project_id" = $1"#) && linux.ends_with("[7]"),
            "{linux}"
        );
        assert!(!linux.contains("projects"), "{linux}");
        assert_eq!(render("kueue"), "FALSE -- binds: []");
    }

    /// Every leaf a statement's words can write has an expression in every
    /// derive channel, so a statement's exclusions and its hidden set are
    /// applied inside the optional statement's read, before its LIMIT.
    #[test]
    fn every_node_leaf_a_statement_writes_has_every_derive_channel() {
        let leaves: Vec<CompositeFilter> = vec![
            CompositeFilter::leaf(LeafNameMixin::new("a", true)),
            CompositeFilter::leaf(GlobNameMixin::new(&[lit("a"), GlobPiece::Star], true, true)),
            CompositeFilter::leaf(GlobNameMixin::new(&[lit("A"), GlobPiece::Star], true, true)),
            CompositeFilter::leaf(FullNameGlobMixin::new("fmt.*")),
            CompositeFilter::leaf(FullNameGlobMixin::new("Fmt.*")),
            CompositeFilter::leaf(ExactNameMixin::new("fmt.Sprintf")),
            CompositeFilter::leaf(CompoundNameMixin::new("fmt.Sprintf")),
            CompositeFilter::leaf(ProjectFilterMixin::new("p")),
            CompositeFilter::leaf(PackageDescendantLeaf::new("fmt").unwrap()),
            type_leaf(),
            CompositeFilter::leaf(DefaultSymbolTypeMixin::new(vec![SYMBOL_TYPE_DATA])),
        ];
        for leaf in leaves {
            assert_eq!(derive_channels(&leaf), [true; 4], "{leaf:?}");
            let not = CompositeFilter::Not(Box::new(leaf.clone()));
            assert_eq!(derive_channels(&not), [true; 4], "{not:?}");
        }
    }

    // === Folding a list of predicates ===

    type AnyBool = CurrentBoolExpr;

    /// `n` predicates `p1 … pn`: raw SQL, so the folded text shows nothing
    /// but the fold.
    fn predicates(n: usize) -> Vec<AnyBool> {
        (1..=n)
            .map(|i| Box::new(OwnedSql::<Bool>::new(format!("p{i}"))) as AnyBool)
            .collect()
    }

    fn folded(n: usize, fold: fn(Vec<AnyBool>) -> Option<AnyBool>) -> String {
        let expr = fold(predicates(n)).expect("a fold of one or more is an expression");
        sql_of(&expr)
    }

    /// The SQL text alone; these predicates bind nothing.
    fn sql_of(expr: &AnyBool) -> String {
        let text = diesel::debug_query::<Pg, _>(expr).to_string();
        text.strip_suffix(" -- binds: []").unwrap().to_string()
    }

    /// The fold as it was: each term wraps everything before it, so the
    /// expression is as deep as the list is long.
    fn left_deep(n: usize, or: bool) -> String {
        let mut terms = predicates(n).into_iter();
        let first = terms.next().unwrap();
        let expr = terms.fold(first, |so_far, term| {
            if or {
                Box::new(so_far.or(term)) as AnyBool
            } else {
                Box::new(so_far.and(term)) as AnyBool
            }
        });
        sql_of(&expr)
    }

    #[test]
    fn a_fold_is_balanced() {
        // One, two and three terms are the text they always were; from four
        // on the parentheses pair the terms up instead of nesting them.
        for (n, or, and) in [
            (1, "p1", "p1"),
            (2, "(p1 OR p2)", "(p1 AND p2)"),
            (3, "((p1 OR p2) OR p3)", "((p1 AND p2) AND p3)"),
            (
                4,
                "((p1 OR p2) OR (p3 OR p4))",
                "((p1 AND p2) AND (p3 AND p4))",
            ),
            (
                5,
                "(((p1 OR p2) OR (p3 OR p4)) OR p5)",
                "(((p1 AND p2) AND (p3 AND p4)) AND p5)",
            ),
        ] {
            assert_eq!(folded(n, fold_or), or, "{n} terms");
            assert_eq!(folded(n, fold_and), and, "{n} terms");
        }
        assert!(fold_or(predicates(0)).is_none());
        assert!(fold_and(predicates(0)).is_none());
    }

    #[test]
    fn a_balanced_fold_moves_parentheses_and_nothing_else() {
        // The same terms, in the same order, joined by the same operator: a
        // conjunction or a disjunction means the same however it is
        // parenthesised, so that is all a fold may change.  Up to three terms
        // it changes nothing at all.
        let bare = |text: String| text.replace(['(', ')'], "");
        for n in 1..=70 {
            for (fold, or) in [
                (fold_or as fn(Vec<AnyBool>) -> Option<AnyBool>, true),
                (fold_and, false),
            ] {
                let (now, before) = (folded(n, fold), left_deep(n, or));
                if n <= 3 {
                    assert_eq!(now, before, "{n} terms");
                }
                assert_eq!(bare(now.clone()), bare(before), "{n} terms");
                // As deep as the list is long, before; its logarithm, now.
                let depth = now.chars().take_while(|c| *c == '(').count();
                assert_eq!(depth, n.next_power_of_two().trailing_zeros() as usize);
            }
        }
    }

    #[test]
    fn a_fold_of_a_long_list_is_shallow() {
        // 200 000 predicates: more than a request can carry (its body is at
        // most 262 144 bytes).  Folded one inside the other, the walk that
        // writes the SQL overflowed a 2 MiB stack at 2 898 of them in a debug
        // build and at 11 881 in a release build, and dropping the expression
        // at 16 333 and at 43 584: a stack overflow aborts the process, so
        // this test killed the test binary.  The thread has the stack of an
        // actix worker.
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                for fold in [fold_or as fn(Vec<AnyBool>) -> Option<AnyBool>, fold_and] {
                    let expr = fold(predicates(200_000)).unwrap();
                    assert!(sql_of(&expr).contains("p200000"));
                    drop(expr);
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
