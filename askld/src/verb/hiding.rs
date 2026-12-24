//! `hide( … )`, `unhide( … )`, a bare `unhide`, and `any(kind)`
//! (`DECISIONS.md` §2 "Carrying" and §4b, decisions 18, 20, 22 and 27).
//!
//! HIDING IS PART OF THE CONTEXT.  `hide(E)` says what not to select:
//! written on a statement it covers that statement alone, on a `context`
//! line every statement of the line's block, at any depth.  `unhide(B)`
//! shows again what B selects (by set: `"b"` out of a hidden
//! `package("test")`); a bare `unhide` shows everything again.  Hidings add
//! up: a different `hide` never replaces one.  None of them selects
//! anything.
//!
//! A hiding word is no filter of its statement and no setting of a kind: it
//! is a term of the statement's hidden set ([`VerbClass::Hiding`]), kept with
//! the DEPTH it was written at ([`HidingVerb::level`]) and its place in the
//! query.  The hidden set of a statement, what its block's record holds and
//! what it writes itself, is compiled into its filter in one place
//! ([`crate::statement::hidden::hidden_set`]).
//!
//! THE LAST WORD THAT COVERS A SYMBOL DECIDES (`DECISIONS.md` §4b): the
//! words apply farther-out blocks first, then in written order within a
//! block, then the statement's own words in written order.  The depth of a
//! word on a `context` line is its block's; the depth of a statement's own
//! word is one deeper than the lines of the block it is written in, so
//! `"Sprintf" unhide` shows again what its block hides.  An `unhide` with
//! nothing hidden before it is accepted everywhere, the top level included,
//! and gets a notice (`crate::statement::notices::hiding`).
//!
//! `any(kind)` cancels the setting of a kind that holds for a block: a
//! nearer `context` line, or a statement's own word, as any setting does.

use crate::parser::Rule;
use crate::parser_context::ParserContext;
use crate::relationship::Relationship;
use crate::span::Span;
use index::db_diesel::CompositeFilter;
use pest::error::Error;
use pest::iterators::Pair;
use std::fmt::Display;
use std::rc::Rc;
use std::sync::Arc;

use super::compound::{build_expr, span_err, validate, PredicateExpr, DOUBLE_NEGATION};
use super::generic::RelationshipVerb;
use super::{Dimension, Filter, Kind, Verb, VerbClass};

/// What a hiding word says, as the hidden set is compiled from it.
#[derive(Debug, Clone)]
pub enum Hiding {
    /// `hide(E)`: the rows `hidden` (`NOT E`) admits are the rows not
    /// hidden.
    Hide {
        level: usize,
        at: usize,
        hidden: CompositeFilter,
    },
    /// `unhide(B)` (`shown` is `B`), or a bare `unhide` (`None`: everything).
    Unhide {
        level: usize,
        at: usize,
        shown: Option<CompositeFilter>,
    },
}

impl Hiding {
    /// The depth the word was written at.
    pub fn level(&self) -> usize {
        match self {
            Hiding::Hide { level, .. } | Hiding::Unhide { level, .. } => *level,
        }
    }

    /// Where the word was written in the query: at one depth, the words
    /// apply in this order ([`crate::statement::hidden`]).
    pub fn at(&self) -> usize {
        match self {
            Hiding::Hide { at, .. } | Hiding::Unhide { at, .. } => *at,
        }
    }

    /// What a `hide(E)` hides: `E`.  `None` for an `unhide`.
    pub fn hides(&self) -> Option<&CompositeFilter> {
        match self {
            Hiding::Hide {
                hidden: CompositeFilter::Not(e),
                ..
            } => Some(e),
            // `hide(not E)` is refused as a double negation.
            Hiding::Hide { .. } | Hiding::Unhide { .. } => None,
        }
    }
}

/// `hide(E)`, `unhide(B)` or a bare `unhide`, with the depth it was written
/// at.
#[derive(Debug)]
pub(crate) struct HidingVerb {
    span: Span,
    /// `hide`: the expression `E`.  `unhide`: `B`, or none for a bare one.
    expr: Option<PredicateExpr>,
    unhide: bool,
    /// The depth it was written at: the block's for a `context` line, one
    /// deeper for a statement's own word
    /// ([`ParserContext::hiding_level`]).
    level: usize,
}

impl Verb for HidingVerb {
    fn name(&self) -> &str {
        if self.unhide {
            "unhide"
        } else {
            "hide"
        }
    }

    fn span(&self) -> pest::Span<'_> {
        self.span.as_pest_span()
    }

    fn class(&self) -> VerbClass {
        VerbClass::Hiding
    }

    fn compound_admission(&self) -> Result<(), String> {
        Err(format!(
            "`{word}( … )` is no part of an expression: write it beside the other words of \
             its statement or `context` line, and what it {does} inside it \
             (`{word}(package(\"a\") or package(\"b\"))`)",
            word = self.name(),
            does = if self.unhide { "shows again" } else { "hides" },
        ))
    }

    fn hiding(&self) -> Option<Hiding> {
        let level = self.level;
        let at = self.span.start();
        let compiled = self.expr.as_ref().map(PredicateExpr::compile);
        Some(if self.unhide {
            Hiding::Unhide {
                level,
                at,
                shown: compiled,
            }
        } else {
            Hiding::Hide {
                level,
                at,
                hidden: CompositeFilter::not(compiled.expect("a `hide` holds what it hides")),
            }
        })
    }
}

impl Display for HidingVerb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.expr {
            Some(expr) => write!(f, "{}({})", self.name(), expr),
            None => write!(f, "{}", self.name()),
        }
    }
}

/// The message for what `hide( … )` or `unhide( … )` does not take.
fn takes_tests(word: &str, what: &str, span: pest::Span<'_>) -> Error<Rule> {
    let done = if word == "unhide" {
        "shown again"
    } else {
        "hidden"
    };
    span_err(
        format!(
            "`{what}` is not {done}: `{word}( … )` takes tests (a name, a glob, a type word, \
             `project(…)`, `package(…)`)"
        ),
        span,
    )
}

/// The expression in the parentheses of `hide( … )` / `unhide( … )`, or
/// none when there are none.  Refused: a source, a relationship, a
/// statement word, `where`, a set word, `not not`.
fn tests_of(
    ctx: &Rc<ParserContext>,
    word: &str,
    pair: Pair<Rule>,
) -> Result<Option<PredicateExpr>, Error<Rule>> {
    let pest_span = crate::span::written(pair.as_span());
    let mut inner = pair.into_inner();
    let _keyword = inner.next();
    let parts: Vec<Pair<Rule>> = inner.collect();
    if parts.is_empty() {
        return Ok(None);
    }
    let flat = || {
        parts.iter().flat_map(|part| {
            std::iter::once(part.clone()).chain(part.clone().into_inner().flatten())
        })
    };
    for part in flat() {
        if matches!(
            part.as_rule(),
            Rule::union_kw
                | Rule::minus_kw
                | Rule::intersect_kw
                | Rule::instances_of
                | Rule::where_kw
        ) {
            return Err(takes_tests(word, part.as_str(), pest_span));
        }
    }
    // `not not x`, refused before the expression is built, as
    // `refuse_repeated_not` does for a statement's terms.
    let mut after_not = false;
    for part in flat() {
        let is_not = part.as_rule() == Rule::not_kw;
        if is_not && after_not {
            return Err(span_err(DOUBLE_NEGATION.to_string(), pest_span));
        }
        after_not = is_not;
    }
    let mut refused = Vec::new();
    let expr = build_expr(ctx, parts.into_iter())?;
    expr.for_each_atom(true, &mut |verb, _| {
        if verb.is_source() || verb.relationship().is_some() || verb.kinds().is_empty() {
            refused.push(verb.span().as_str().trim().to_string());
        }
    });
    if let Some(what) = refused.first() {
        return Err(takes_tests(word, what, pest_span));
    }
    // What `hide` leaves in is `not E`, and a `not` directly under it is a
    // double negation, as it always was; what `unhide` shows again is `B`.
    if word == "hide" {
        validate(&PredicateExpr::Not(Box::new(expr.clone())), pest_span)?;
    } else {
        validate(&expr, pest_span)?;
    }
    Ok(Some(expr))
}

/// `hide(E)`: what `E` selects is left out (`DECISIONS.md` §2 "Hiding").
/// ONE RULE FOR WHERE A WORD ACTS: written on a statement it covers that
/// statement only; on a `context` line it covers every statement of the
/// line's block, at any depth.  `E` is an expression of tests, as a
/// statement writes them (a name, a glob, a type word, `project(…)`,
/// `package(…)`); a source, a relationship and a statement word are refused.
///
/// What a name in `E` hides is what the name selects (`DECISIONS.md` §2:
/// "hides what E selects"), the leaf name for a plain `"x"`.  (The label
/// `x` anywhere in a dotted name was `filter("compound_name", "x")`, removed
/// in L3 with nothing in its place, decision 6.)
pub(super) fn build_hide(
    ctx: &Rc<ParserContext>,
    span: Span,
    pair: Pair<Rule>,
) -> Result<Arc<dyn Verb>, Error<Rule>> {
    let pest_span = crate::span::written(pair.as_span());
    let Some(expr) = tests_of(ctx, "hide", pair)? else {
        return Err(span_err(
            "`hide` takes what it hides: `context hide(package(\"fmt\"))`".to_string(),
            pest_span,
        ));
    };
    Ok(Arc::new(HidingVerb {
        span,
        expr: Some(expr),
        unhide: false,
        level: ctx.hiding_level(),
    }))
}

/// `unhide(B)` shows again what B selects of what is hidden before it, by
/// set, of any kind; a bare `unhide` shows again everything hidden before
/// it.  On a statement it covers that statement only (`"Sprintf" unhide`
/// finds a hidden Sprintf there); on a `context` line every statement of the
/// block.  It never selects, and it is never refused for having nothing to
/// show: at the top level, or before any `hide`, it gets a notice
/// (`DECISIONS.md` §4b).
pub(super) fn build_unhide(
    ctx: &Rc<ParserContext>,
    span: Span,
    pair: Pair<Rule>,
) -> Result<Arc<dyn Verb>, Error<Rule>> {
    let expr = tests_of(ctx, "unhide", pair)?;
    Ok(Arc::new(HidingVerb {
        span,
        expr,
        unhide: true,
        level: ctx.hiding_level(),
    }))
}

/// `any(type)`, `any(project)`, `any(package)`: the setting of the kind
/// cancelled, for the statement it is written on or, on a `context` line,
/// for the block.  It holds the kind as a setting does, so a nearer
/// `context` line, or a statement's own word, replaces it, and two of the
/// kind in one block are refused; it constrains nothing.
#[derive(Debug)]
pub(crate) struct AnySetting {
    span: Span,
    kind: Kind,
    dimension: Dimension,
}

impl Verb for AnySetting {
    fn name(&self) -> &str {
        "any"
    }

    fn span(&self) -> pest::Span<'_> {
        self.span.as_pest_span()
    }

    fn class(&self) -> VerbClass {
        VerbClass::Predicate
    }

    fn dimension(&self) -> Option<Dimension> {
        Some(self.dimension)
    }

    fn kinds(&self) -> Vec<Kind> {
        vec![self.kind]
    }

    fn compound_admission(&self) -> Result<(), String> {
        Err(format!(
            "`any({})` cancels a setting and is no part of an expression: write it beside \
             the other words of its statement or `context` line",
            self.kind.word()
        ))
    }

    fn as_filter<'a>(&'a self) -> Option<&'a dyn Filter> {
        Some(self)
    }
}

impl Filter for AnySetting {
    /// It constrains nothing: what it does is replace the setting of its
    /// kind ([`crate::command::Command::extend`]).
    fn get_composite_filter(&self) -> Option<CompositeFilter> {
        None
    }
}

impl Display for AnySetting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "any({})", self.kind.word())
    }
}

/// Every `any(kind)` there is, as a message offers them: "`any(type)`,
/// `any(project)`, `any(package)` or `any(relationship)`".
fn any_kinds_written() -> String {
    let written: Vec<String> = Kind::CANCELLED_BY_ANY
        .iter()
        .map(|kind| format!("`any({})`", kind.word()))
        .collect();
    match written.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
        None => unreachable!("`any( … )` cancels some kind"),
    }
}

/// `any(kind)`, from its word.  `any(relationship)` is the relationship
/// that reaches a statement by any of the four, as a word or a `context`
/// line sets one.
///
/// A top-level `context any(kind)` cancels nothing (nothing is set outside
/// the query), and is accepted, silently (`DECISIONS.md` §4b: `any(kind)`
/// with no setting of that kind to cancel stays silent).
pub(super) fn build_any_kind(span: Span, pair: Pair<Rule>) -> Result<Arc<dyn Verb>, Error<Rule>> {
    let pest_span = crate::span::written(pair.as_span());
    let word = pair
        .into_inner()
        .find(|part| part.as_rule() == Rule::ident)
        .map(|part| part.as_str().to_string())
        .unwrap_or_default();
    let Some(kind) = Kind::CANCELLED_BY_ANY
        .into_iter()
        .find(|kind| kind.word() == word)
    else {
        let what = if word == Kind::Name.word() {
            "a name is no setting, and nothing holds one for a block to cancel. "
        } else {
            ""
        };
        return Err(span_err(
            format!(
                "`any({word})`: {what}`any( … )` cancels the setting of a kind: write {}",
                any_kinds_written()
            ),
            pest_span,
        ));
    };
    let dimension = match kind {
        Kind::Type => Dimension::Type,
        Kind::Project => Dimension::Project,
        Kind::Package => Dimension::Package,
        Kind::Relationship => return Ok(RelationshipVerb::joined(span, Relationship::any())),
        Kind::Name => unreachable!("`any( … )` cancels no name: Kind::CANCELLED_BY_ANY"),
    };
    Ok(Arc::new(AnySetting {
        span,
        kind,
        dimension,
    }))
}
