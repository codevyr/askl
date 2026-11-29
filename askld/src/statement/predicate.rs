//! The statement record's predicate: what a statement's words say about the
//! rows it selects, folded ONCE, when the statement is made
//! ([`crate::statement::Statement::new_full`]), and read from there by every
//! read, probe, scope and notice that needs it.
//!
//! Each flavour the engine used to fold for itself at the site that needed it
//! is a method here, answering exactly what that fold answered:
//!
//! | method | the fold it replaces |
//! |---|---|
//! | [`StatementPredicate::filter_parts`] | the per-read `filters().filter_map(get_composite_filter)` (derive, left-out and by-id reads) |
//! | [`StatementPredicate::conjunction`] | `CompositeFilter::and` of those terms (layer populate, a selector's own read) |
//! | [`StatementPredicate::constraint`] | `Command::constraint_predicate` |
//! | [`StatementPredicate::probe`] | `Command::probe_predicate` |
//! | [`StatementPredicate::scope_condition`] | `Command::get_selector_composite_filter` |
//! | [`StatementPredicate::fused`] | `fuse_predicate` over the statement's emitting selectors |
//! | [`StatementPredicate::refinement`] | the probe phase's `pp.or(sc).or(cp)` |
//!
//! And the notices have methods of their own, named for what they are for
//! rather than borrowed from a read: [`StatementPredicate::for_notice`],
//! [`StatementPredicate::filters_for_notice`] and
//! [`StatementPredicate::no_match_probes`].
//!
//! The old folds are still in place beside every site, and a `debug_assert`
//! there compares their answer to the record's by [`CompositeFilter::hash_into`]
//! ([`same`], [`same_opt`], [`same_parts`]).  The next unit deletes them.

use crate::command::Command;
use crate::verb::{OwnPredicate, Selector};
use index::db_diesel::CompositeFilter;
use sha2::{Digest, Sha256};

/// A statement's predicate, folded once from its final command.
#[derive(Debug)]
pub struct StatementPredicate {
    /// Each filter verb's term, in source order.  A filter that constrains
    /// nothing (a bare `any`) has no term.
    filter_parts: Vec<CompositeFilter>,
    /// `AND` of `filter_parts`; the empty `AND` (no constraint) when there
    /// are none.
    conjunction: CompositeFilter,
    /// The cardinality probe's predicate: `Some` iff the statement is
    /// anchored and every selector is fusable.
    probe: Option<CompositeFilter>,
    /// The honest-OR condition the statement's neighbours scope by: `None`
    /// when any selector cannot say itself as a predicate, or there is none.
    scope_condition: Option<CompositeFilter>,
    /// The one query the emitting selectors (fusable, not layer-backed) fold
    /// into; `None` when the statement has none.
    fused: Option<CompositeFilter>,
    /// Per emitting selector, in order: the existence probe of its own
    /// branch, `None` for a branch that adds nothing to the filters.
    no_match_probes: Vec<Option<CompositeFilter>>,
    /// Every selector is non-constraining: the statement lists what its
    /// neighbours relate to and names nothing itself.
    listing: bool,
}

impl StatementPredicate {
    /// THE fold.  `command` is final: parsed, with the inherited terms
    /// cloned or skipped ([`Command::derive`]) and the slot cascade applied.
    pub fn of(command: &Command) -> Self {
        let filter_parts: Vec<CompositeFilter> = command
            .filters()
            .filter_map(|f| f.get_composite_filter())
            .collect();
        let conjunction = CompositeFilter::and(filter_parts.clone());

        let selectors: Vec<&dyn Selector> = command.selectors().collect();
        let own: Vec<OwnPredicate> = selectors.iter().map(|s| s.own_predicate()).collect();

        // `filters ∧ OR(branches)`; an unconstrained branch widens the OR to
        // the filters alone.
        let fuse = |branches: &[&OwnPredicate]| -> CompositeFilter {
            let mut or_parts: Vec<CompositeFilter> = Vec::new();
            let mut unconstrained = false;
            for branch in branches {
                match branch {
                    OwnPredicate::Filter(Some(f)) => or_parts.push(f.clone()),
                    OwnPredicate::Filter(None) => unconstrained = true,
                    OwnPredicate::Opaque => {
                        unreachable!("fusable selector must expose an own predicate")
                    }
                }
            }
            let mut parts = filter_parts.clone();
            if !unconstrained && !or_parts.is_empty() {
                parts.push(CompositeFilter::or(or_parts));
            }
            CompositeFilter::and(parts)
        };

        let probe = (command.is_anchored()
            && !selectors.is_empty()
            && selectors.iter().all(|s| s.fusable()))
        .then(|| fuse(&own.iter().collect::<Vec<_>>()));

        let scope_condition = {
            let branches: Option<Vec<CompositeFilter>> = selectors
                .iter()
                .map(|s| s.build_composite_filter(&filter_parts))
                .collect();
            branches.and_then(|branches| match branches.len() {
                0 => None,
                _ => Some(CompositeFilter::or(branches)),
            })
        };

        let emitting: Vec<&OwnPredicate> = selectors
            .iter()
            .zip(&own)
            .filter(|(s, _)| !s.has_layer_spec() && s.fusable())
            .map(|(_, own)| own)
            .collect();
        let fused = (!emitting.is_empty()).then(|| fuse(&emitting));
        let no_match_probes = emitting
            .iter()
            .map(|branch| match branch {
                OwnPredicate::Filter(Some(own)) => {
                    let mut parts = filter_parts.clone();
                    parts.push(own.clone());
                    Some(CompositeFilter::and(parts))
                }
                _ => None,
            })
            .collect();

        let listing = selectors.iter().all(|s| s.is_non_constraining_selector());

        Self {
            filter_parts,
            conjunction,
            probe,
            scope_condition,
            fused,
            no_match_probes,
            listing,
        }
    }

    /// The terms of the filter conjunction, in source order: what a derive
    /// read, a left-out read and a by-id re-read conjoin with leaves of their
    /// own.
    pub fn filter_parts(&self) -> &[CompositeFilter] {
        &self.filter_parts
    }

    /// The filter conjunction, the empty `AND` when there is no filter: what
    /// a layer populate and a selector's own read are scoped by.
    pub fn conjunction(&self) -> &CompositeFilter {
        &self.conjunction
    }

    /// The filter conjunction when there is a filter: the predicate a derive
    /// path applies for a statement that names nothing.
    pub fn constraint(&self) -> Option<&CompositeFilter> {
        (!self.filter_parts.is_empty()).then_some(&self.conjunction)
    }

    /// The predicate a cardinality probe runs, when one exists: the statement
    /// is anchored and every selector is fusable, so its whole emission is
    /// one read of this predicate.
    pub fn probe(&self) -> Option<&CompositeFilter> {
        self.probe.as_ref()
    }

    /// What the statement's neighbours scope by while it is not yet
    /// computed: every selector's predicate, ORed.  `None` (unscoped) when any
    /// selector cannot say itself as one, since a narrowed OR would be
    /// permanent for scope fusion.
    pub fn scope_condition(&self) -> Option<&CompositeFilter> {
        self.scope_condition.as_ref()
    }

    /// The predicate of the one query the statement's emitting selectors
    /// (fusable, not layer-backed) share: `filters ∧ OR(own predicates)`.
    pub fn fused(&self) -> Option<&CompositeFilter> {
        self.fused.as_ref()
    }

    /// What a refinement round probes: the fused predicate, else the scope
    /// condition, else -- for a statement that names nothing -- the filter
    /// conjunction (the empty `AND` when there is none: such a statement
    /// admits everything and is probed with exactly that).
    pub fn refinement(&self) -> Option<&CompositeFilter> {
        self.probe
            .as_ref()
            .or(self.scope_condition.as_ref())
            .or(self.listing.then_some(&self.conjunction))
    }

    /// What the statement itself asks for, as a notice about what an edge
    /// passed over names it (`passed_over.rs`).  The same rule as
    /// [`Self::refinement`] today, which is where the notices took it from;
    /// it has its own name because what a notice describes and what a probe
    /// reads are two questions, free to part.
    pub fn for_notice(&self) -> Option<&CompositeFilter> {
        self.probe
            .as_ref()
            .or(self.scope_condition.as_ref())
            .or(self.listing.then_some(&self.conjunction))
    }

    /// The filters a notice about the slots a listing passed over tests
    /// against (`slots_passed_over`): the filter conjunction when there is a
    /// filter, as [`Self::constraint`] is today.
    pub fn filters_for_notice(&self) -> Option<&CompositeFilter> {
        (!self.filter_parts.is_empty()).then_some(&self.conjunction)
    }

    /// The "matched no symbols" note of a fused statement with several
    /// branches: per emitting selector, in the order the statement emits
    /// them, the existence probe of that branch alone (`filters ∧ own`), and
    /// `None` for a branch with no constraint of its own, which matches
    /// whenever the statement does.
    pub fn no_match_probes(&self) -> &[Option<CompositeFilter>] {
        &self.no_match_probes
    }
}

fn digest(filter: &CompositeFilter) -> [u8; 32] {
    let mut h = Sha256::new();
    filter.hash_into(&mut h);
    h.finalize().into()
}

/// The record's answer and an old fold's answer are the same predicate, by
/// [`CompositeFilter::hash_into`].  For the `debug_assert`s beside the old
/// folds.
pub(crate) fn same(a: &CompositeFilter, b: &CompositeFilter) -> bool {
    digest(a) == digest(b)
}

/// [`same`], for a flavour that may have no predicate.
pub(crate) fn same_opt(a: Option<&CompositeFilter>, b: Option<&CompositeFilter>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => same(a, b),
        _ => false,
    }
}

/// [`same`], term by term.
pub(crate) fn same_parts(a: &[CompositeFilter], b: &[CompositeFilter]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
}
