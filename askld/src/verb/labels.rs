use crate::verb::Args;
use crate::{
    execution_context::{selector_state_with, SelectorRegistry},
    execution_state::{DependencyKind, DependencyRole},
    parser::Rule,
    span::Span,
};
use anyhow::{bail, Result};
use async_trait::async_trait;
use index::db_diesel::{CompositeFilter, EphContext, Index, ScopeContext, Selection};
use index::db_diesel::{FamilyDemands, ReadBound};
use pest::error::ErrorVariant::CustomError;
use std::fmt::Display;
use std::sync::Arc;

use crate::{cfg::ControlFlowGraph, execution_context::ExecutionContext, statement::Statement};

use super::{
    listing_notifier_blocks, ConstraintAction, DeriveMethod, Labeler, NotificationContext,
    Selector, Verb, VerbClass,
};

#[derive(Debug)]
pub(super) struct LabelVerb {
    span: Span,
    pub(super) label: String,
    inherit: bool,
}

impl LabelVerb {
    pub(super) const NAME: &'static str = "label";

    pub(super) fn new(span: Span, args: &Args) -> Result<Arc<dyn Verb>> {
        args.accepts(1, &["inherit"])?;

        let inherit = args.named_bool("inherit")?.unwrap_or(false);

        if args.no_positional() {
            bail!("Expected a positional argument");
        }
        Ok(Arc::new(Self {
            span,
            label: args.str_at(0, "label name")?.to_string(),
            inherit,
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

    fn derive_method(&self) -> DeriveMethod {
        if self.inherit {
            DeriveMethod::Clone
        } else {
            DeriveMethod::Skip
        }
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

    fn derive_method(&self) -> DeriveMethod {
        DeriveMethod::Skip
    }

    fn as_selector<'a>(&'a self) -> Option<&'a dyn Selector> {
        Some(self)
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

    /// The label's rows, as its statement holds them.
    async fn derive_from_provider(
        &self,
        ctx: &mut ExecutionContext,
        _index: &Index,
        provider: &Statement,
    ) -> Result<Option<Selection>> {
        Ok(provider
            .get_selection(&ctx)
            .map(|selection| (*selection).clone()))
    }

    /// The selection below is the label's rows, not listed out of the
    /// parent, so no listing left anything out.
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
        _asked: Option<&index::db_diesel::Related>,
    ) -> Result<ConstraintAction, pest::error::Error<Rule>> {
        // The listing rule holds here as well: a listing provider or parent
        // may seed this selector, but must not narrow one that has already
        // resolved.
        let has_selection = selector_state_with(registry, self, |state| state.selection.is_some());
        if listing_notifier_blocks(notifier.get_state().role, has_selection) {
            return Ok(ConstraintAction::Skip);
        }

        let mut changed = false;
        let mut warnings = vec![];
        let span = Span::from_pest(self.span(), notifier.command().span().input());
        let constrained = selector_state_with(registry, self, |state| {
            if state.selection.is_some() {
                // A statement that becomes a subset here says so, as it
                // does on the default path.
                (changed, warnings) = state.constrain_saying_cut(
                    dependency,
                    &notif_ctx.role,
                    notif_ctx.rel_type,
                    span,
                    notif_ctx.receiver_is_echo,
                );
                true
            } else {
                false
            }
        });

        if constrained {
            return Ok(ConstraintAction::Constrained(changed, warnings));
        }

        if notif_ctx.role == DependencyRole::Child {
            return Err(pest::error::Error::new_from_span(
                CustomError {
                    message: format!(
                        "Use verb '{}' is not resolvable because of a circular dependency.",
                        self.label
                    ),
                },
                self.span.as_pest_span(),
            ));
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
