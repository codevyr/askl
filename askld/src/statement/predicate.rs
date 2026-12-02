//! The statement record's predicate: what a statement's words say about the
//! rows it selects, folded ONCE, when the statement is made
//! ([`crate::statement::Statement::new_full`]), and read from there by every
//! read, probe, scope and notice that needs it.
//!
//! | method | what reads it |
//! |---|---|
//! | [`StatementPredicate::filter_parts`] | the derive, left-out and by-id reads, which conjoin the terms with leaves of their own |
//! | [`StatementPredicate::conjunction`] | the layer populate and a selector's own read |
//! | [`StatementPredicate::probe`] | the cardinality probe of the first round |
//! | [`StatementPredicate::scope_condition`] | the neighbours' scopes while the statement is not computed |
//! | [`StatementPredicate::fused`] | the one read the emitting selectors share |
//! | [`StatementPredicate::refinement`] | a refinement round's probe |
//!
//! And the notices have methods of their own, named for what they are for
//! rather than borrowed from a read: [`StatementPredicate::for_notice`],
//! [`StatementPredicate::filters_for_notice`] and
//! [`StatementPredicate::no_match_probes`].
//!
//! Every answer is a [`NodePredicate`], a predicate on one symbol row: how a
//! read walks to the neighbours ([`index::db_diesel::Traversal`]) is the
//! read's, not the statement's.

use crate::command::Command;
use crate::verb::{OwnPredicate, Selector};
use index::db_diesel::{CompositeFilter, NodePredicate};

/// A statement's predicate, folded once from its final command.
#[derive(Debug)]
pub struct StatementPredicate {
    /// Each filter verb's term, in source order.  A filter that constrains
    /// nothing (a bare `any`) has no term.
    filter_parts: Vec<CompositeFilter>,
    /// `AND` of `filter_parts`; the empty `AND` (no constraint) when there
    /// are none.
    conjunction: NodePredicate,
    /// The cardinality probe's predicate: `Some` iff the statement is
    /// anchored and every selector is fusable.
    probe: Option<NodePredicate>,
    /// The honest-OR condition the statement's neighbours scope by: `None`
    /// when any selector cannot say itself as a predicate, or there is none.
    scope_condition: Option<NodePredicate>,
    /// The one query the emitting selectors (fusable, not layer-backed) fold
    /// into; `None` when the statement has none.
    fused: Option<NodePredicate>,
    /// Per emitting selector, in order: the existence probe of its own
    /// branch, `None` for a branch that adds nothing to the filters.
    no_match_probes: Vec<Option<NodePredicate>>,
    /// Every selector is non-constraining: the statement lists what its
    /// neighbours relate to and names nothing itself.
    listing: bool,
    /// The statement constrains on its own (no [`Command::is_non_constraining`]):
    /// it names what to start from, and is in its component's core (law 8,
    /// [`crate::statement::core`]).
    constraining: bool,
}

impl StatementPredicate {
    /// THE fold.  `command` is final: parsed, with the terms its block holds
    /// cloned ([`Command::derive`]) and those its own terms replace removed.
    /// `hidden` is its hidden set ([`crate::statement::hidden::hidden_set`]):
    /// terms of the filter, after those that hold for the block and before
    /// the statement's own, so that every read, probe and scope that tests
    /// the filter leaves the hidden rows out before it selects anything.
    pub fn of(command: &Command, hidden: Vec<CompositeFilter>) -> Self {
        let mut filter_parts: Vec<CompositeFilter> = command
            .filters()
            .filter_map(|f| f.get_composite_filter())
            .collect();
        let at = command.inherited_filter_count();
        filter_parts.splice(at..at, hidden);
        let conjunction = NodePredicate::and(filter_parts.clone());

        let selectors: Vec<&dyn Selector> = command.selectors().collect();
        let own: Vec<OwnPredicate> = selectors.iter().map(|s| s.own_predicate()).collect();

        // `filters ∧ OR(branches)`; an unconstrained branch widens the OR to
        // the filters alone.
        let fuse = |branches: &[&OwnPredicate]| -> NodePredicate {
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
            NodePredicate::and(parts)
        };

        let probe = (command.is_anchored()
            && !selectors.is_empty()
            && selectors.iter().all(|s| s.fusable()))
        .then(|| fuse(&own.iter().collect::<Vec<_>>()));

        // Honest OR: selectors in a command are ORed, so if ANY selector
        // cannot say itself as a predicate (user verbs, layer verbs, units),
        // the whole OR widens to `None` (unscoped), never narrows to the
        // subset that could.  A narrowed scope is recoverable for edge
        // prefetches (the notification pass re-constrains with real ids) but
        // PERMANENT for scope fusion, which materialises only what the scope
        // admits.
        let scope_condition = {
            let branches: Option<Vec<CompositeFilter>> = selectors
                .iter()
                .map(|s| s.build_composite_filter(&filter_parts))
                .collect();
            branches.and_then(|branches| match branches.len() {
                0 => None,
                _ => Some(NodePredicate::new(CompositeFilter::or(branches))),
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
                    Some(NodePredicate::and(parts))
                }
                _ => None,
            })
            .collect();

        let listing = selectors.iter().all(|s| s.is_non_constraining_selector());
        let constraining = !command.is_non_constraining();

        Self {
            filter_parts,
            conjunction,
            probe,
            scope_condition,
            fused,
            no_match_probes,
            listing,
            constraining,
        }
    }

    /// Whether the statement constrains on its own: it names what to start
    /// from, which puts it in its component's core whatever its neighbours
    /// are ([`crate::statement::core::core_roles`]).
    pub fn constraining(&self) -> bool {
        self.constraining
    }

    /// The terms of the filter conjunction, in source order: what a derive
    /// read, a left-out read and a by-id re-read conjoin with leaves of their
    /// own.
    pub fn filter_parts(&self) -> &[CompositeFilter] {
        &self.filter_parts
    }

    /// The filter conjunction, the empty `AND` when there is no filter: what
    /// a layer populate and a selector's own read are scoped by.
    pub fn conjunction(&self) -> &NodePredicate {
        &self.conjunction
    }

    /// The predicate a cardinality probe runs, when one exists: the statement
    /// is anchored and every selector is fusable, so its whole emission is
    /// one read of this predicate.
    pub fn probe(&self) -> Option<&NodePredicate> {
        self.probe.as_ref()
    }

    /// What the statement's neighbours scope by while it is not yet
    /// computed: every selector's predicate, ORed.  `None` (unscoped) when any
    /// selector cannot say itself as one, since a narrowed OR would be
    /// permanent for scope fusion.
    pub fn scope_condition(&self) -> Option<&NodePredicate> {
        self.scope_condition.as_ref()
    }

    /// The predicate of the one query the statement's emitting selectors
    /// (fusable, not layer-backed) share: `filters ∧ OR(own predicates)`.
    pub fn fused(&self) -> Option<&NodePredicate> {
        self.fused.as_ref()
    }

    /// What a refinement round probes: the fused predicate, else the scope
    /// condition, else -- for a statement that names nothing -- the filter
    /// conjunction (the empty `AND` when there is none: such a statement
    /// admits everything and is probed with exactly that).
    pub fn refinement(&self) -> Option<&NodePredicate> {
        self.probe
            .as_ref()
            .or(self.scope_condition.as_ref())
            .or(self.listing.then_some(&self.conjunction))
    }

    /// What the statement itself asks for, as a notice about what an edge
    /// passed over names it (`notices/`).  The same rule as
    /// [`Self::refinement`] today, which is where the notices took it from;
    /// it has its own name because what a notice describes and what a probe
    /// reads are two questions, free to part.
    pub fn for_notice(&self) -> Option<&NodePredicate> {
        self.probe
            .as_ref()
            .or(self.scope_condition.as_ref())
            .or(self.listing.then_some(&self.conjunction))
    }

    /// The filters a notice about the slots a listing passed over tests
    /// against (`slots_passed_over`): the filter conjunction when there is a
    /// filter.
    pub fn filters_for_notice(&self) -> Option<&NodePredicate> {
        (!self.filter_parts.is_empty()).then_some(&self.conjunction)
    }

    /// The "matched no symbols" note of a fused statement with several
    /// branches: per emitting selector, in the order the statement emits
    /// them, the existence probe of that branch alone (`filters ∧ own`), and
    /// `None` for a branch with no constraint of its own, which matches
    /// whenever the statement does.
    pub fn no_match_probes(&self) -> &[Option<NodePredicate>] {
        &self.no_match_probes
    }
}
