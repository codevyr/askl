//! How a read walks from a statement to its neighbours: the TRAVERSAL half
//! of what used to be one filter tree.
//!
//! A [`super::NodePredicate`] says which symbol rows a statement means and
//! answers only the channels that look at one row (`compose_current`, the
//! four `compose_derive_*`, `compose_objects`).  What a listing shows, the
//! complement it passed over, and which enclosing instance counts as a
//! reference's container are said here, and answer only the four family
//! channels.  The two never answered the same channel, and these settings
//! were only ever written by the engine, always as top-level conjuncts, so
//! they are a struct of settings and not leaves of a tree: what used to be
//! asked of a tree's shape ("is a traversal leaf in it?") is a field read
//! here ([`Traversal::constrains_has_children`]).
//!
//! A channel's conjuncts are rendered in one order: the listing
//! (`direct_only` or `innermost_only`), its complement (`folded_only`), then
//! the outer-parent bound.  Every place that builds a traversal wrote its
//! settings in that order, so the SQL is the text the tree rendered.

use super::mixins::{
    fold_and, ChildrenBoolExpr, EphSqlFragment, EphVisibility, HasChildrenBoolExpr,
    HasParentsBoolExpr, ParentsBoolExpr, TraversalMode,
};
use crate::symbols::SymbolInstanceId;
use diesel::sql_types::Bool;

/// The traversal settings of one read: a conjunction, so a struct.  The
/// default walks everything the edge reaches.
///
/// A READ UNDER A LISTING IS PARTITIONED.  `Index::cached_load_partitioned`
/// splits the rows a read JOINS by their layers (all of them root rows, or
/// not), so a test on the joined rows alone is answered the same in either
/// half and in one read over roots and chain (`sql/partition.rs` checks it
/// per shape).  Every listing and complement test is such a test, in every
/// mode:
///
/// | Channel | default (`Unfolded`, `Unnest`) | `Nested` | complement |
/// |---|---|---|---|
/// | has-children | `NOT contained_symbols.folded` | `contained_instances.nesting_level = symbol_instances.nesting_level + 1` | `contained_symbols.folded` |
/// | children | `NOT symbols.folded` | `symbol_refs.nesting_level = parent_decls.nesting_level + 1` | `symbols.folded` |
/// | has-parents | `NOT container_symbols.folded` | `symbol_instances.nesting_level = container_instances.nesting_level + 1` | `container_symbols.folded` |
/// | parents | `NOT parent_symbols.folded` | `symbol_refs.nesting_level = parent_decls.nesting_level + 1` | `parent_symbols.folded` |
///
/// each a column of a table the channel's read joins.  (They used to
/// consult other rows: a correlated NOT EXISTS, then fold depths.)  The
/// outer-parent bound is the one setting that is not
/// ([`Self::outer_parent`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Traversal {
    /// Bounds children and has-children to one scope's reach.
    direct_only: Option<TraversalMode>,
    /// The parent-side counterpart of `direct_only`.
    innermost_only: Option<TraversalMode>,
    /// The complement of the default listing: what `direct_only` and
    /// `innermost_only` leave out in [`TraversalMode::Unfolded`].
    folded_only: bool,
    /// Leaves out the nested parent instances of a references read; `None`
    /// when there are no parents to leave out (never an empty list).
    outer_parent: Option<Vec<SymbolInstanceId>>,
}

fn fragment(sql: &'static str) -> EphSqlFragment<Bool> {
    EphSqlFragment::<Bool>::builder().sql(sql).build()
}

impl Traversal {
    /// List under `mode` on the children side: has-children and children
    /// keep the descendants `mode` reaches.
    pub fn direct_only(mut self, mode: TraversalMode) -> Self {
        self.direct_only = Some(mode);
        self
    }

    /// List under `mode` on the parent side.
    pub fn innermost_only(mut self, mode: TraversalMode) -> Self {
        self.innermost_only = Some(mode);
        self
    }

    /// Keep only what a default listing leaves out: the folded symbols.
    ///
    /// It selects nothing a query shows.  A derive read run a second time
    /// with this in place of the listing returns exactly the neighbours the
    /// first one passed over, which is what lets a listing SAY that it left
    /// something out instead of reading as "there is nothing more here".
    pub fn folded_only(mut self) -> Self {
        self.folded_only = true;
        self
    }

    /// Leave out the references whose enclosing instance sits inside one of
    /// `parent_ids`.  No parents, nothing to leave out.
    ///
    /// NOT A TEST ON THE ROWS A READ JOINS, so a read under it is never
    /// partitioned: `NOT EXISTS (SELECT 1 FROM index.symbol_instances op
    /// WHERE op.id = ANY(..) AND .. AND op.layer = ANY(..))` decides a
    /// reference by an instance row the read does not join, which can be an
    /// ephemeral one while every joined row is a root row; a persistent half,
    /// which sees root rows only, would keep the reference that one read over
    /// roots and chain leaves out.  It renders on the children channel only,
    /// and its one reader, the references read of
    /// `Index::find_child_instance_ids`, reads with Combined visibility.
    pub fn outer_parent(mut self, parent_ids: &[SymbolInstanceId]) -> Self {
        self.outer_parent = (!parent_ids.is_empty()).then(|| parent_ids.to_vec());
        self
    }

    /// Whether [`Self::compose_has_children`] returns `Some`: the shape of
    /// the has-children read (filtered, or through the candidates).
    pub fn constrains_has_children(&self) -> bool {
        self.direct_only.is_some() || self.folded_only
    }

    pub fn compose_has_children(&self, _vis: &EphVisibility) -> Option<HasChildrenBoolExpr> {
        let mut exprs: Vec<HasChildrenBoolExpr> = Vec::new();
        if let Some(mode) = self.direct_only {
            // `X { Y }` LISTS X'S DESCENDANTS WHOSE SYMBOL IS NOT FOLDED.  The
            // base query already restricts to descendants via the DFS
            // interval, so the default mode adds one predicate, on the symbol
            // row the query joins anyway.
            //
            // Folding is the symbol's and says only "not listed by default";
            // it is not a level in the tree.  It used to be: this compared
            // fold DEPTHS, so a generated symbol was hidden when it sat inside
            // another generated symbol and listed when it sat directly in a
            // function -- and containment had to keep references out of
            // generated declarations so the depths came out right.  Now a
            // reference inside `CHECK(sizeof(struct x))` sits in the
            // declaration `CHECK` generated, `f { }` reaches `x` through it,
            // and the generated declaration is absent because nobody wrote
            // its name, wherever it sits.
            //
            // Strict depth+1 is what `nested` asks for, and it is NOT the
            // default: with module -> directory -> file -> declarations a
            // real chain, a module's children are FILES, and `mod { func }`
            // would be empty.
            let sql = match mode {
                TraversalMode::Nested => {
                    "contained_instances.nesting_level = symbol_instances.nesting_level + 1"
                }
                TraversalMode::Unfolded | TraversalMode::Unnest => "NOT contained_symbols.folded",
            };
            exprs.push(Box::new(fragment(sql)));
        }
        if self.folded_only {
            exprs.push(Box::new(fragment("contained_symbols.folded")));
        }
        fold_and(exprs)
    }

    pub fn compose_children(&self, vis: &EphVisibility) -> Option<ChildrenBoolExpr> {
        let mut exprs: Vec<ChildrenBoolExpr> = Vec::new();
        if let Some(mode) = self.direct_only {
            // Same rule as the has-children side, for references instead of
            // instances: a reference is listed when the symbol it names is
            // not folded.  `symbols` is the referenced symbol in this query.
            let sql = match mode {
                TraversalMode::Nested => {
                    "symbol_refs.nesting_level = parent_decls.nesting_level + 1"
                }
                TraversalMode::Unfolded | TraversalMode::Unnest => "NOT symbols.folded",
            };
            exprs.push(Box::new(fragment(sql)));
        }
        if self.folded_only {
            exprs.push(Box::new(fragment("symbols.folded")));
        }
        if let Some(parent_ids) = &self.outer_parent {
            debug_assert!(
                vis.is_combined(),
                "the outer-parent bound is not a test on the rows a read joins: \
                 a read under it is never partitioned"
            );
            exprs.push(Box::new(
                EphSqlFragment::<Bool>::builder()
                    .sql(
                        "NOT EXISTS (\
                            SELECT 1 FROM index.symbol_instances op \
                            WHERE op.id = ANY(",
                    )
                    .bind(parent_ids.clone())
                    .sql(format!(
                        ") AND op.object_id = parent_decls.object_id AND {} AND ",
                        super::fragments::contains("op", "parent_decls")
                    ))
                    .eph_visibility("op.layer", vis)
                    .sql(")")
                    .build(),
            ));
        }
        fold_and(exprs)
    }

    pub fn compose_has_parents(&self, _vis: &EphVisibility) -> Option<HasParentsBoolExpr> {
        let mut exprs: Vec<HasParentsBoolExpr> = Vec::new();
        if let Some(mode) = self.innermost_only {
            // Symmetric with the children side: the containers whose symbol
            // is not folded.  NOT strictly one level up -- a bare `{"a"}` is
            // expected to surface the whole chain (the enclosing function,
            // its file, its directory).  A generated declaration in that
            // chain is passed over like any other folded symbol; the function
            // around it is still there.  `nested` is the way to ask for
            // exactly the one level up.
            let sql = match mode {
                TraversalMode::Nested => {
                    "symbol_instances.nesting_level = container_instances.nesting_level + 1"
                }
                TraversalMode::Unfolded | TraversalMode::Unnest => "NOT container_symbols.folded",
            };
            exprs.push(Box::new(fragment(sql)));
        }
        if self.folded_only {
            exprs.push(Box::new(fragment("container_symbols.folded")));
        }
        fold_and(exprs)
    }

    pub fn compose_parents(&self, _vis: &EphVisibility) -> Option<ParentsBoolExpr> {
        let mut exprs: Vec<ParentsBoolExpr> = Vec::new();
        if let Some(mode) = self.innermost_only {
            // The reference side of the same question, and the exact mirror
            // of the children side: which of the instances enclosing this
            // reference count as its container.
            //
            // Without it the upward refs read is unbounded, so `{ "data_d" }`
            // returns every instance the reference sits inside no matter what
            // mode was asked for.  The default lists the enclosing
            // declarations whose symbol is not folded -- the function, its
            // file, its directory -- and `nested` only the one the reference
            // sits in directly.
            let sql = match mode {
                TraversalMode::Nested => {
                    "symbol_refs.nesting_level = parent_decls.nesting_level + 1"
                }
                TraversalMode::Unfolded | TraversalMode::Unnest => "NOT parent_symbols.folded",
            };
            exprs.push(Box::new(fragment(sql)));
        }
        if self.folded_only {
            exprs.push(Box::new(fragment("parent_symbols.folded")));
        }
        fold_and(exprs)
    }
}
