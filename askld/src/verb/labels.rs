use crate::verb::Args;
use crate::{
    execution_state::{DependencyKind, DependencyRole},
    span::Span,
};
use anyhow::{bail, Result};
use async_trait::async_trait;
use index::db_diesel::{CompositeFilter, EphContext, Index, ScopeContext, Selection};
use index::db_diesel::{FamilyDemands, LabelRowsMixin, NodePredicate, ReadBound};
use index::symbols::{InstanceType, SymbolId, SymbolInstanceId};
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

    /// The rows the label holds that pass this statement's words ([`Held`]).
    ///
    /// A LABEL USE IS A STATEMENT LIKE ANY OTHER (`DECISIONS.md` §4h; units
    /// U4b, M3): unmarked it stands for the instances its label's statement
    /// ended with, with `symbol` for their symbols, every row of them.  It is
    /// read as a statement that names them is, with its scopes, family
    /// demands and bound: the read cap (in symbols) and the row budget bound
    /// it as any statement's own read.
    ///
    /// THE TESTS AFTER `where` FILTER THE SOURCE (`DECISIONS.md` §1): the
    /// statement's filter, carried terms and hidden set included, is in the
    /// same SQL.  A cut label gives what it has, and what comes of it is cut.
    async fn derive_from_provider(
        &self,
        ctx: &mut ExecutionContext,
        index: &Index,
        provider: &Statement,
        user: &Statement,
        parent_scope: ScopeContext,
        children_scope: ScopeContext,
        demands: FamilyDemands,
        bound: ReadBound,
    ) -> Result<Option<Selection>> {
        let Some(rows) = provider.get_selection(&ctx) else {
            return Ok(None);
        };
        let mut held = Held::default();
        held.add(provider, &rows);
        let mut parts: Vec<CompositeFilter> = user.predicate().filter_parts().to_vec();
        parts.push(held.test(user.stands_for_symbols()));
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

/// WHAT A LABEL HOLDS (`DECISIONS.md` §4h, "A label use stands for
/// instances; `symbol` widens it"; unit M3): what its statements stood for
/// and ended with, each kept row's thing whole.
///
/// - A row of a statement that stands for instances is that instance; a
///   container row is a place of the container, one thing by nature, so the
///   label holds every place of it (its kept places witnessed its lines
///   there; the container is the thing).
/// - A row of a statement that says `symbol` is a place of its symbol: the
///   label holds every instance of it.
///
/// An unmarked use stands for those instances; a use that says `symbol`
/// for their symbols, every row of them.  The mark is the one switch
/// ([`Held::test`]); both are one test on the instance row
/// ([`LabelRowsMixin`]).  A cut label (its statement's answer was cut) holds
/// what it has: a lower bound.
#[derive(Debug, Default)]
pub(crate) struct Held {
    /// The rows that are their own thing.
    instances: Vec<SymbolInstanceId>,
    /// The symbols every row of which is held (of a statement that says
    /// `symbol`).
    whole: Vec<SymbolId>,
    /// The containers every place of which is held.
    places_of: Vec<SymbolId>,
    /// The symbols of all it holds: what a use that says `symbol` stands
    /// for.
    symbols: Vec<SymbolId>,
    /// A statement it holds the rows of was cut: a lower bound.
    pub(crate) cut: bool,
}

impl Held {
    /// Add what `provider` ended with, `rows`.
    pub(crate) fn add(&mut self, provider: &Statement, rows: &Selection) {
        self.cut |= rows.cut();
        let marked = provider.stands_for_symbols();
        for node in &rows.nodes {
            let symbol = node.symbol_id();
            self.symbols.push(symbol);
            if marked {
                self.whole.push(symbol);
            } else if node.symbol_instance.instance_type == InstanceType::Containment as i32 {
                self.places_of.push(symbol);
            } else {
                self.instances.push(node.instance_id());
            }
        }
    }

    /// Whether it holds nothing.
    pub(crate) fn is_empty(&self) -> bool {
        self.symbols.is_empty()
    }

    /// The test a use's rows pass: one of the rows it holds, or, `marked`
    /// (the use says `symbol`), a row of one of their symbols.
    pub(crate) fn test(&self, marked: bool) -> CompositeFilter {
        CompositeFilter::leaf(if marked {
            LabelRowsMixin::of_symbols(&self.symbols)
        } else {
            LabelRowsMixin::new(&self.instances, &self.whole, &self.places_of)
        })
    }
}
