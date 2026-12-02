//! `context`, the word that begins a `context` line (decision 27,
//! `DECISIONS.md` §2 "Carrying").
//!
//! A `context` line holds words a statement could write for itself (a type,
//! a project, a package, a relationship, a limit, nesting) and `hide( … )`,
//! and they hold for every statement of the query, at any depth.  The line
//! is no statement: it selects nothing and is drawn as nothing.  Every
//! `context` line of the query is built before any statement is
//! (`crate::parser`), so where it stands decides nothing.
//!
//! OPEN (L2a), the conservative readings kept: a `context` line with no words
//! is accepted and holds nothing; `inherit(…)` on a `context` line is
//! accepted and changes nothing (the line holds for every statement
//! already; `inherit` goes in L2b).

use crate::verb::Args;
use crate::{parser_context::ParserContext, span::Span};
use anyhow::Result;
use std::sync::Arc;

use super::{DeriveMethod, Verb, VerbClass};

#[derive(Debug)]
pub(super) struct ContextVerb {
    span: Span,
}

impl ContextVerb {
    pub(super) const NAME: &'static str = "context";

    pub(super) fn new(span: Span, args: &Args) -> Result<Arc<dyn Verb>> {
        args.accepts(0, &[])?;
        Ok(Arc::new(Self { span }))
    }
}

impl Verb for ContextVerb {
    fn name(&self) -> &str {
        ContextVerb::NAME
    }

    fn span(&self) -> pest::Span<'_> {
        self.span.as_pest_span()
    }

    fn class(&self) -> VerbClass {
        VerbClass::Env
    }

    fn derive_method(&self) -> DeriveMethod {
        DeriveMethod::Skip
    }

    fn compound_admission(&self) -> std::result::Result<(), String> {
        Err(
            "`context` begins its line and is no part of an expression: write \
             `context` first, and the words it holds after it"
                .to_string(),
        )
    }

    /// Redirect the rest of this line to the query's context record, so that
    /// its words hold for every statement.  Where the word may stand is
    /// [`ParserContext::open_context_line`]'s to say.
    fn update_context(&self, ctx: &ParserContext) -> Result<bool> {
        ctx.open_context_line()?;
        Ok(true)
    }
}
