use crate::verb::Args;
use crate::{
    execution_state::{DependencyKind, DependencyRole},
    span::Span,
};
use anyhow::{bail, Result};
use async_trait::async_trait;
use index::db_diesel::{CompositeFilter, EphContext, Index, Operand, ScopeContext, Selection};
use index::db_diesel::{FamilyDemands, ReadBound};
use std::fmt::Display;
use std::sync::Arc;

use crate::{cfg::ControlFlowGraph, execution_context::ExecutionContext, statement::Statement};

use super::{Labeler, Selector, Verb, VerbClass};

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

    fn get_label(&self) -> Option<String> {
        Some(self.label.clone())
    }
}

impl Display for UserVerb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "UserVerb(label={})", self.label)
    }
}
