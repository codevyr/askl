//! How a read walks from a statement to its neighbours: the TRAVERSAL half
//! of what used to be one filter tree.
//!
//! A [`super::NodePredicate`] says which symbol rows a statement means and
//! answers only the channels that look at one row (`compose_current`, the four
//! `compose_derive_*`, `compose_objects`).  What an optional statement shows,
//! the complement it passed over, and which enclosing instance counts as a
//! reference's container are said here, and answer only the four family
//! channels.  The two never answered the same channel, and these settings were
//! only ever written by the engine, always as top-level conjuncts, so they are
//! a struct of settings and not leaves of a tree: what used to be asked of a
//! tree's shape ("is a traversal leaf in it?") is a field read here
//! ([`Traversal::constrains_has_children`]).
//!
//! A channel's conjuncts are rendered in one order: the listing
//! (`direct_only` or `innermost_only`), its complement (`folded_only`), then
//! the outer-parent bound.  Every place that builds a traversal wrote its
//! settings in that order, so the SQL is the text the tree rendered.
//!
//! The outer-parent bound is not a [`Traversal`] setting but the second half
//! of a [`ChildTraversal`], the type only the combined references read of a
//! children derive takes: every partitioned read takes a `Traversal`, so a
//! partitioned read under the bound does not compile.

use super::mixins::{
    fold_and, ChildrenBoolExpr, EphSqlFragment, EphVisibility, HasChildrenBoolExpr,
    HasParentsBoolExpr, ParentsBoolExpr, TraversalMode,
};
use crate::symbols::SymbolInstanceId;
use diesel::sql_types::Bool;

/// The traversal settings of one read: a conjunction, so a struct.  The
/// default walks everything the edge reaches.
///
/// A READ UNDER AN OPTIONAL STATEMENT IS PARTITIONED.
/// `Index::cached_load_partitioned` splits the rows a read JOINS by their
/// layers (all of them root rows, or not), so a test on the joined rows alone
/// is answered the same in either half and in one read over roots and chain
/// (`sql/partition.rs` checks it per shape).  Every listing and complement test
/// is such a test, in every mode:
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
/// outer-parent bound is the one test that is not, and it is not here: it
/// is a [`ChildTraversal`] ([`Self::outer_parent`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Traversal {
    /// Bounds children and has-children to one scope's reach.
    direct_only: Option<TraversalMode>,
    /// The parent-side counterpart of `direct_only`.
    innermost_only: Option<TraversalMode>,
    /// The complement of the default listing: what `direct_only` and
    /// `innermost_only` leave out in [`TraversalMode::Unfolded`].
    folded_only: bool,
}

/// The traversal of a children derive (`Index::find_child_instance_ids`):
/// a [`Traversal`], and the outer-parent bound its references read is under.
///
/// Only that read takes it, and it reads with Combined visibility; a
/// partitioned read takes a `Traversal` and cannot be given one of these
/// (the `compile_fail` example at [`Traversal::outer_parent`]).  Should one
/// still be rendered under a partitioned visibility, [`Self::compose_children`]
/// refuses with an error, in release too.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChildTraversal {
    traversal: Traversal,
    /// Leaves out the nested parent instances of a references read; `None`
    /// when there are no parents to leave out (never an empty list).
    outer_parent: Option<Vec<SymbolInstanceId>>,
}

impl From<Traversal> for ChildTraversal {
    /// The traversal with no outer-parent bound.
    fn from(traversal: Traversal) -> Self {
        Self {
            traversal,
            outer_parent: None,
        }
    }
}

impl ChildTraversal {
    /// The traversal the partitioned reads of the derive take: everything
    /// but the outer-parent bound.
    pub fn traversal(&self) -> &Traversal {
        &self.traversal
    }

    /// WHAT A PAIR IS JUDGED ON, where it is not what the listing shows
    /// (units PA2, TT1): a pair is one parent thing and one target symbol
    /// over ALL the lines between them, so `nested` (one level down, the
    /// only mode that reads a level) chooses which of its rows are shown,
    /// never what the pair is.  The same traversal without the level, then;
    /// `None` where the listing's traversal reads no level (what it admits is
    /// what a pair is judged on: the folded symbols it leaves out are target
    /// symbols, never shown).
    pub fn pair_facts(&self) -> Option<ChildTraversal> {
        (self.traversal.direct_only == Some(TraversalMode::Nested)).then(|| ChildTraversal {
            traversal: Traversal {
                direct_only: None,
                ..self.traversal.clone()
            },
            outer_parent: self.outer_parent.clone(),
        })
    }

    /// The children channel: the traversal's conjuncts, then the
    /// outer-parent bound, folded as one conjunction (the SQL a single
    /// traversal holding all of them rendered).  An error when the bound is
    /// set and `vis` is not Combined: the bound decides a reference by an
    /// instance row the read does not join, so it cannot be split by layers.
    pub fn compose_children(
        &self,
        vis: &EphVisibility,
    ) -> anyhow::Result<Option<ChildrenBoolExpr>> {
        let mut exprs = self.traversal.children_conjuncts();
        if let Some(parent_ids) = &self.outer_parent {
            anyhow::ensure!(
                vis.is_combined(),
                "internal error: the outer-parent bound is not a test on the rows a read \
                 joins, and a read under it is never partitioned"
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
        Ok(fold_and(exprs))
    }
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

    /// Keep only what a default optional statement leaves out: the folded
    /// symbols.
    ///
    /// It selects nothing a query shows.  A derive read run a second time with
    /// this in place of the listing returns exactly the neighbours the first
    /// one passed over, which is what lets an optional statement SAY that it
    /// left something out instead of reading as "there is nothing more here".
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
    ///
    /// A partitioned read takes a [`Traversal`]; a traversal under the
    /// outer-parent bound is not one, so it cannot reach a partitioned read:
    ///
    /// ```compile_fail,E0308
    /// use index::db_diesel::Traversal;
    /// fn partitioned_read(_listing: Option<&Traversal>) {}
    /// let bounded = Traversal::default().outer_parent(&[]);
    /// partitioned_read(Some(&bounded));
    /// ```
    pub fn outer_parent(self, parent_ids: &[SymbolInstanceId]) -> ChildTraversal {
        ChildTraversal {
            traversal: self,
            outer_parent: (!parent_ids.is_empty()).then(|| parent_ids.to_vec()),
        }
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

    pub fn compose_children(&self, _vis: &EphVisibility) -> Option<ChildrenBoolExpr> {
        fold_and(self.children_conjuncts())
    }

    /// The children channel's conjuncts, in their order, not yet folded.
    fn children_conjuncts(&self) -> Vec<ChildrenBoolExpr> {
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
        exprs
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_diesel::{EphContext, RootLayer};

    fn eph() -> EphContext {
        let mut eph = EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 7,
            name: "p".to_string(),
            hash: vec![0; 32],
        }]);
        eph.push_materialisation(&[(7, -3)]);
        eph
    }

    /// THE OUTER-PARENT BOUND IS NEVER RENDERED UNDER A PARTITIONED
    /// VISIBILITY, in release too: an error, not a wrong row from a cache
    /// shared across chains.  Combined renders it; without the bound every
    /// visibility renders the listing.
    #[test]
    fn the_outer_parent_bound_refuses_a_partitioned_visibility() {
        let eph = eph();
        let bounded = Traversal::default()
            .direct_only(TraversalMode::Unfolded)
            .outer_parent(&SymbolInstanceId::all([3]));
        let unbounded =
            ChildTraversal::from(Traversal::default().direct_only(TraversalMode::Unfolded));
        for vis in [EphVisibility::root_only(&eph), EphVisibility::arm(&eph, 0)] {
            let err = bounded.compose_children(&vis).err().expect("refused");
            assert!(err.to_string().contains("never partitioned"), "{err}");
            assert!(unbounded.compose_children(&vis).unwrap().is_some());
        }
        assert!(bounded
            .compose_children(&EphVisibility::combined(&eph))
            .unwrap()
            .is_some());
    }

    /// An empty parent list is no bound: the plain traversal.
    #[test]
    fn no_parents_is_no_bound() {
        let listing = Traversal::default().folded_only();
        assert_eq!(
            listing.clone().outer_parent(&[]),
            ChildTraversal::from(listing)
        );
    }
}
