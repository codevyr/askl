use crate::verb::Args;
use crate::{
    execution_state::{DependencyKind, DependencyRole},
    span::Span,
};
use anyhow::{bail, Result};
use async_trait::async_trait;
use index::db_diesel::{CompositeFilter, EphContext, Index, Operand, ScopeContext, Selection};
use index::db_diesel::{FamilyDemands, NodePredicate, ReadBound, SymbolIdMixin};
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

    /// The rows of the label's SYMBOLS that pass this statement's tests.
    ///
    /// A LABEL USE STANDS FOR ITS LABEL'S SYMBOLS (`DECISIONS.md` §4g, "A";
    /// unit U4b): the symbols the label's statement ended with, whatever
    /// rows of them it kept, and the use reads every visible row of them
    /// its own words admit, as a statement that names them reads, with its
    /// scopes, family demands and bound: the read cap (in symbols) and the
    /// row budget bound it as any statement's own read.
    ///
    /// THE TESTS AFTER `where` FILTER THE SOURCE (`DECISIONS.md` §1): the
    /// statement's filter, carried terms and hidden set included, is in the
    /// same SQL.  A cut label gives the symbols it has, and what comes of
    /// it is cut.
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
        let symbols = match rows.symbol_ids() {
            Operand::Whole(ids) => ids.into_ids(),
            Operand::Cut(ids) => ids.legacy_cut_ids().to_vec(),
        };
        let mut parts: Vec<CompositeFilter> = predicate.filter_parts().to_vec();
        parts.push(CompositeFilter::leaf(SymbolIdMixin::new(&symbols)));
        let filter = NodePredicate::and(parts);
        let mut selection = index
            .find_symbol(
                &filter,
                parent_scope,
                children_scope,
                demands,
                bound,
                &ctx.eph,
            )
            .await?
            .into_inner();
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
