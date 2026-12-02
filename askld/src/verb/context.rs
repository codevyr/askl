//! `context`, the word that begins a `context` line (decision 27,
//! `DECISIONS.md` §2 "Carrying").
//!
//! A `context` line holds words a statement could write for itself (a type,
//! a project, a package, a relationship, a limit, nesting) and `hide( … )`,
//! and they hold for every statement of its block, at any depth: at the top
//! level the whole query, in braces the statements of the braces and not
//! their owner.  The line is no statement: it selects nothing and is drawn
//! as nothing.  Every `context` line of a block is built before any
//! statement of it is (`crate::parser`, `crate::scope::build_scope`), so
//! where it stands decides nothing.
//!
//! OPEN (L2a), the conservative reading kept: a `context` line with no words
//! is accepted and holds nothing.

use crate::verb::Args;
use crate::{parser_context::ParserContext, span::Span};
use anyhow::Result;
use std::sync::Arc;

use super::{Verb, VerbClass};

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
