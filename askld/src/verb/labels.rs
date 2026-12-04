use crate::verb::Args;
use crate::{
    execution_context::{selector_state_with, SelectorRegistry},
    execution_state::{DependencyKind, DependencyRole},
    parser::Rule,
    span::Span,
};
use anyhow::{bail, Result};
use async_trait::async_trait;
use index::db_diesel::{CompositeFilter, EphContext, Index, Operand, ScopeContext, Selection};
use index::db_diesel::{FamilyDemands, ReadBound};
use std::fmt::Display;
use std::sync::Arc;

use crate::{cfg::ControlFlowGraph, execution_context::ExecutionContext, statement::Statement};

use super::{
    optional_notifier_blocks, ConstraintAction, Labeler, NotificationContext, Selector, Verb,
    VerbClass,
};

#[derive(Debug)]
pub(super) struct LabelVerb {
    span: Span,
    pub(super) label: String,
}

impl LabelVerb {
    pub(super) const NAME: &'static str = "label";

    pub(super) fn new(span: Span, args: &Args) -> Result<Arc<dyn Verb>> {
        args.accepts(1, &[])?;

        if args.no_positional() {
            bail!("Expected a positional argument");
        }
        Ok(Arc::new(Self {
            span,
            label: args.str_at(0, "label name")?.to_string(),
        }))
    }
}

impl Verb for LabelVerb {
    fn name(&self) -> &str {
        LabelVerb::NAME
    }

    fn span(&self) -> pest::Span<'_> {
        self.span.as_pest_span()
    }

    fn class(&self) -> VerbClass {
        VerbClass::Binding
    }

    fn as_labeler<'a>(&'a self) -> Option<&'a dyn Labeler> {
        Some(self)
    }
}

impl Labeler for LabelVerb {
    fn get_label(&self) -> Option<String> {
        Some(self.label.clone())
    }
}

#[derive(Debug)]
pub(super) struct UserVerb {
    span: Span,
    pub(super) label: String,
}

impl UserVerb {
    pub(super) const NAME: &'static str = "use";

    pub(super) fn new(span: Span, args: &Args) -> Result<Arc<dyn Verb>> {
        args.accepts(1, &[])?;

        if args.no_positional() {
            bail!("Expected a positional argument");
        }
        Ok(Arc::new(Self {
            span,
            label: args.str_at(0, "label name")?.to_string(),
        }))
    }
}

impl Verb for UserVerb {
    fn name(&self) -> &str {
        UserVerb::NAME
    }

    fn span(&self) -> pest::Span<'_> {
        self.span.as_pest_span()
    }

    fn class(&self) -> VerbClass {
        VerbClass::Binding
    }

    fn as_selector<'a>(&'a self) -> Option<&'a dyn Selector> {
        Some(self)
    }

    fn is_source(&self) -> bool {
        true
    }

    fn label_used(&self) -> Option<&str> {
        Some(&self.label)
    }
}

#[async_trait(?Send)]
impl Selector for UserVerb {
    fn dependency_kind(&self, role: DependencyRole) -> DependencyKind {
        match role {
            DependencyRole::User => DependencyKind::Necessary,
            _ => DependencyKind::Sufficient,
        }
    }

    async fn select_from_all_impl(
        &self,
        _cfg: &ControlFlowGraph,
        _filter: CompositeFilter,
        _parent_scope: ScopeContext,
        _children_scope: ScopeContext,
        _demands: FamilyDemands,
        _bound: ReadBound,
        _eph: &EphContext,
    ) -> Result<Option<Selection>> {
        Ok(None)
    }

    /// The label's rows, as its statement holds them, filtered by this
    /// statement's tests.
    ///
    /// THE TESTS AFTER `where` FILTER THE SOURCE (`DECISIONS.md` §1).  A
    /// label use took its label's rows as they were and never read its own
    /// statement's filters, so a test beside a label was silently ignored:
    /// `@x "vfs_read" or "READ_ONCE"; #x func` returned the macro too
    /// (`6-selections.md` §2).  Every other source reads its statement's
    /// filter, carried terms included (`search` in its populate and its layer
    /// read, `all` in its own read); a label use now does too, by its
    /// label's ids, with the test in SQL.  With no filter the label's rows
    /// are taken as they are, as before.
    async fn derive_from_provider(
        &self,
        ctx: &mut ExecutionContext,
        index: &Index,
        provider: &Statement,
        predicate: &crate::statement::StatementPredicate,
        parent_scope: ScopeContext,
        children_scope: ScopeContext,
        demands: FamilyDemands,
        bound: ReadBound,
    ) -> Result<Option<Selection>> {
        let Some(rows) = provider.get_selection(&ctx) else {
            return Ok(None);
        };
        if predicate.filter_parts().is_empty() {
            return Ok(Some((*rows).clone()));
        }
        // A cut label is filtered by the rows it has, and what comes of it
        // is cut.
        let ids = match rows.instance_ids() {
            Operand::Whole(ids) => ids.ids().to_vec(),
            Operand::Cut(ids) => ids.legacy_cut_ids().to_vec(),
        };
        let mut selection = super::find_symbol_by_instance_id(
            index,
            predicate,
            &ids,
            parent_scope,
            children_scope,
            demands,
            bound,
            &ctx.eph,
        )
        .await?;
        selection.budget_bounded |= rows.budget_bounded;
        if rows.cut() {
            selection.mark_cut();
        }
        Ok(Some(selection))
    }

    /// The selection below is the label's rows, not listed out of the
    /// parent, so no optional statement left anything out.
    async fn left_out_of_parent(
        &self,
        _ctx: &mut ExecutionContext,
        _index: &Index,
        _predicate: &crate::statement::StatementPredicate,
        _parent: &Statement,
        _notif_ctx: &NotificationContext,
    ) -> Result<Option<crate::verb::LeftOut>> {
        Ok(None)
    }

    /// A label use takes its rows from the label, never from its parent.
    async fn derive_from_parent(
        &self,
        _ctx: &mut ExecutionContext,
        _index: &Index,
        _predicate: &crate::statement::StatementPredicate,
        _parent: &Statement,
        _notif_ctx: &NotificationContext,
        _parent_scope: ScopeContext,
        _children_scope: ScopeContext,
        _demands: FamilyDemands,
        _bound: ReadBound,
    ) -> Result<Option<Selection>> {
        bail!("Cannot derive a label use from its parent")
    }

    fn try_constrain_notification(
        &self,
        registry: &mut SelectorRegistry,
        dependency: &Selection,
        notif_ctx: &NotificationContext,
        notifier: &Statement,
        _own: &Span,
        asked: Option<&index::db_diesel::Related>,
    ) -> Result<ConstraintAction, pest::error::Error<Rule>> {
        // The rule for optional statements holds here as well: an optional provider
        // or parent may seed this selector, but must not narrow one that has
        // already resolved.
        let has_selection = selector_state_with(registry, self, |state| state.selection.is_some());
        if optional_notifier_blocks(notifier.get_state().role, has_selection) {
            return Ok(ConstraintAction::Skip);
        }

        let mut changed = false;
        let mut warnings = vec![];
        let span = Span::from_pest(self.span(), notifier.command().span().input());
        let constrained = selector_state_with(registry, self, |state| {
            if state.selection.is_some() {
                // A statement that becomes a subset here says so, as it
                // does on the default path.  And what the index said about
                // the rows the lists leave open decides them, as it does
                // there: a label's rows carry the families of the label's
                // own statement, not of this one's neighbours, so without
                // the answer every row was dropped as unproven and the use
                // was called cut, which also kept it from narrowing its
                // parent (`quiet @k "g"; "main" { #k }` kept main).
                (changed, warnings) = state.constrain_saying_cut(
                    dependency,
                    &notif_ctx.role,
                    notif_ctx.rel_type,
                    span,
                    notif_ctx.receiver_is_echo,
                    asked,
                );
                true
            } else {
                false
            }
        });

        if constrained {
            return Ok(ConstraintAction::Constrained(changed, warnings));
        }

        // A label use is given its label's rows before anything else
        // notifies it: the label is an earlier statement's, at its fixpoint
        // (`Statement::run_tree_worklist`).  So a use with no rows here has a
        // label that has none, and a parent or a child cannot give it any
        // (`derive_from_parent` refuses): it stays as it is.  (This used to
        // be refused as a "circular dependency", which it was only when the
        // label was defined in the same statement -- refused before anything
        // runs now -- and otherwise only when the order said so.)
        if notif_ctx.role == DependencyRole::Child {
            return Ok(ConstraintAction::Skip);
        }
        Ok(ConstraintAction::Derive)
    }

    fn get_label(&self) -> Option<String> {
        Some(self.label.clone())
    }
}

impl Display for UserVerb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "UserVerb(label={})", self.label)
    }
}
