//! SOURCES (`DECISIONS.md` §1, `6-selections.md`; roadmap unit L1b).
//!
//! A source is a set fixed before any candidate is looked at: a label use
//! (`#x`, `use("x")`), `search(…)`, `loc(…)`, `layer { }`, and `all`
//! ([`Verb::is_source`]).  Tests are true or false of one symbol.  The two
//! never take each other's words:
//!
//! - sources join with `union` (today's two sources side by side, under a
//!   word); `and`, `or`, `not` join tests and never take a source;
//! - a written source is followed by `where` and its one filter: the tests
//!   after it filter the source (`#x where func`); a test beside a source
//!   without `where` is refused, and so are two sources side by side;
//! - parentheses stand where `union` meets `where`: `(#x union #y) where
//!   func`; a filtered source in parentheses is that source.
//!
//! This module builds the expressions that hold a source or a set word, and
//! says what is wrong with the ones that mix the two families; the
//! statement builder (`statement/parse.rs`) puts a statement's terms
//! together.  What a source and its filter then select is today's: the
//! filter is the statement's filter, which every source reads (a label use
//! through [`crate::verb::Selector::derive_from_provider`]).
//!
//! OPEN (L1b), each the conservative reading, for the user to decide:
//! - the refusals offer only `union`, the one set word this unit has (the
//!   decisions also offer `intersect`, and `all minus #x` for `not #x`);
//! - a filtered source as an operand of `union` (`#x union (#y where
//!   func)`) is refused: it needs a filter per operand, a set step of A11;
//!   the message offers the filter of the whole union.

use crate::parser::Rule;
use crate::parser_context::ParserContext;
use crate::span::Span;
use index::db_diesel::CompositeFilter;
use pest::error::Error;
use pest::error::ErrorVariant::CustomError;
use pest::iterators::Pair;
use pest::pratt_parser::{Assoc, Op, PrattParser};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use super::compound::{build_compound_filter, Place};
use super::kind::{two_of_a_kind, WrittenTerm};
use super::{construct_verb, install_verb, Verb};

/// What a term that is a source says of itself to the statement builder.
#[derive(Debug, Clone)]
pub(crate) struct SourceTerm {
    /// The term as written, trimmed.
    pub text: String,
    /// It is a `union` not in parentheses: a `where` beside it would be
    /// read two ways.
    pub bare_union: bool,
    /// The tests of a filtered source in parentheses (`(#x where func)`),
    /// as written.
    pub filter: Option<Vec<String>>,
    /// What every row of the source is ([`Verb::rows_always`]), when every
    /// operand says.
    pub rows_always: Option<CompositeFilter>,
}

impl SourceTerm {
    pub(crate) fn of_verb(verb: &dyn Verb, text: String) -> Self {
        SourceTerm {
            text,
            bare_union: false,
            filter: None,
            rows_always: verb.rows_always(),
        }
    }
}

/// The words a source can start with, as the grammar spells them: a term
/// that holds one, `union` or `where` is built here.  A word is classified
/// by its verb ([`Verb::is_source`]) once built; this only decides which
/// builder a term goes to, so it errs on the side of this one, which builds
/// every atom as the expression builder does.
const SOURCE_WORDS: [&str; 5] = ["search", "loc", "layer", "use", "all"];

/// Whether `pair` (a `compound_filter`) holds a source, `union` or `where`
/// anywhere, groups included.
pub(crate) fn involves_sources(pair: &Pair<Rule>) -> bool {
    pair.clone()
        .into_inner()
        .flatten()
        .any(|p| match p.as_rule() {
            Rule::union_kw | Rule::where_kw | Rule::use_shortcut => true,
            Rule::generic_verb => p
                .into_inner()
                .next()
                .is_some_and(|ident| SOURCE_WORDS.contains(&ident.as_str())),
            _ => false,
        })
}

/// An expression over sources and tests, as written.
enum SetExpr {
    Atom(Arc<dyn Verb>, Span),
    /// `( … )`, with the filter written inside it after `where`.
    Group {
        inner: Box<SetExpr>,
        filter: Option<Vec<WrittenTerm>>,
        text: String,
    },
    Union(Vec<SetExpr>),
    Or(Vec<SetExpr>),
    And(Vec<SetExpr>),
    Not(Box<SetExpr>),
}

/// What an expression is, once its operands are checked.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Source,
    /// A source with its filter, in parentheses.
    Filtered,
    Test,
}

impl SetExpr {
    fn text(&self) -> String {
        let joined = |parts: &[SetExpr], word: &str| {
            parts
                .iter()
                .map(|p| p.text())
                .collect::<Vec<_>>()
                .join(word)
        };
        match self {
            SetExpr::Atom(_, span) => span.as_str().trim().to_string(),
            SetExpr::Group { text, .. } => text.clone(),
            SetExpr::Union(parts) => joined(parts, " union "),
            SetExpr::Or(parts) => joined(parts, " or "),
            SetExpr::And(parts) => joined(parts, " and "),
            SetExpr::Not(inner) => format!("not {}", inner.text()),
        }
    }

    /// The expression, checked: a set word takes sources, a logical word
    /// tests, and `where` a source.
    fn class(&self) -> Result<Class, String> {
        match self {
            SetExpr::Atom(verb, _) => Ok(if verb.is_source() {
                Class::Source
            } else {
                Class::Test
            }),
            SetExpr::Not(inner) => match inner.class()? {
                Class::Test => Ok(Class::Test),
                _ => Err(format!(
                    "`not` takes a test, and `{}` is a source",
                    inner.text()
                )),
            },
            SetExpr::Or(parts) => {
                let (sources, tests) = split(parts)?;
                if sources.is_empty() {
                    return Ok(Class::Test);
                }
                let quoted = sources
                    .iter()
                    .map(|s| format!("`{}`", s.text()))
                    .collect::<Vec<_>>()
                    .join(", ");
                let are = if sources.len() == 1 {
                    "is a source"
                } else {
                    "are sources"
                };
                Err(match tests.first() {
                    None => format!(
                        "`or` joins tests, and {quoted} {are}: write `{}`",
                        sources
                            .iter()
                            .map(|s| s.text())
                            .collect::<Vec<_>>()
                            .join(" union ")
                    ),
                    Some(test) => format!(
                        "`or` joins tests, and {quoted} {are}: {}",
                        label_and_union(&sources[0].text(), test)
                    ),
                })
            }
            SetExpr::And(parts) => {
                let (sources, tests) = split(parts)?;
                match sources.first() {
                    None => Ok(Class::Test),
                    Some(source) => Err(format!(
                        "`and` joins tests, and `{}` is a source: write `{} where {}`",
                        source.text(),
                        source.text(),
                        tests
                            .iter()
                            .map(|t| t.text())
                            .collect::<Vec<_>>()
                            .join(" and ")
                    )),
                }
            }
            SetExpr::Union(parts) => {
                let first_source = parts
                    .iter()
                    .find(|p| p.class() == Ok(Class::Source))
                    .map(|p| p.text());
                // No source at all: tests that meant `or`.
                if parts.iter().all(|p| p.class() == Ok(Class::Test)) {
                    return Err(format!(
                        "`union` joins sources, and {} are tests: join tests with `or`: `{}`",
                        parts
                            .iter()
                            .map(|p| format!("`{}`", p.text()))
                            .collect::<Vec<_>>()
                            .join(", "),
                        parts
                            .iter()
                            .map(|p| p.text())
                            .collect::<Vec<_>>()
                            .join(" or ")
                    ));
                }
                for part in parts {
                    match part.class()? {
                        Class::Source => {}
                        Class::Test => {
                            let source = first_source.clone().unwrap_or_else(|| "#x".to_string());
                            return Err(format!(
                                "`union` joins sources, and `{}` is a test: {}",
                                part.text(),
                                if part.names_a_start() {
                                    label_and_union(&source, part)
                                } else {
                                    format!("write `{source} where {}`", part.text())
                                }
                            ));
                        }
                        Class::Filtered => {
                            return Err(format!(
                                "`union` takes sources as they are, and `{}` is filtered: \
                                 filter the union as a whole, `({}) where …`",
                                part.text(),
                                parts
                                    .iter()
                                    .map(|p| p.unfiltered_text())
                                    .collect::<Vec<_>>()
                                    .join(" union ")
                            ));
                        }
                    }
                }
                Ok(Class::Source)
            }
            SetExpr::Group {
                inner,
                filter: None,
                ..
            } => inner.class(),
            SetExpr::Group {
                inner,
                filter: Some(terms),
                ..
            } => {
                let class = inner.class()?;
                if let SetExpr::Union(_) = **inner {
                    return Err(union_meets_where(&inner.text(), terms));
                }
                match class {
                    Class::Test => Err(where_needs_a_source()),
                    Class::Filtered => Err(format!(
                        "one `where` per statement: write `{} where {}`",
                        inner.unfiltered_text(),
                        inner
                            .filter_texts()
                            .into_iter()
                            .chain(terms.iter().map(|t| t.text.clone()))
                            .collect::<Vec<_>>()
                            .join(" ")
                    )),
                    Class::Source if terms.is_empty() => Err(where_takes_tests(&inner.text())),
                    Class::Source => Ok(Class::Filtered),
                }
            }
        }
    }

    /// A test that names where to start (a name, a glob, `func("x")`): one
    /// that could stand alone under a label.
    fn names_a_start(&self) -> bool {
        match self {
            SetExpr::Atom(verb, _) => verb.anchor_kind().is_some(),
            _ => true,
        }
    }

    /// The text of the source without the filter of its parentheses.
    fn unfiltered_text(&self) -> String {
        match self {
            SetExpr::Group {
                inner,
                filter: Some(_),
                ..
            } => inner.text(),
            SetExpr::Group { inner, .. } => inner.unfiltered_text(),
            other => other.text(),
        }
    }

    fn filter_texts(&self) -> Vec<String> {
        match self {
            SetExpr::Group {
                filter: Some(terms),
                ..
            } => terms.iter().map(|t| t.text.clone()).collect(),
            SetExpr::Group { inner, .. } => inner.filter_texts(),
            _ => Vec::new(),
        }
    }

    /// The sources of a checked source expression, in the order written.
    fn sources(&self, out: &mut Vec<(Arc<dyn Verb>, Span)>) {
        match self {
            SetExpr::Atom(verb, span) => out.push((verb.clone(), span.clone())),
            SetExpr::Group { inner, .. } => inner.sources(out),
            SetExpr::Union(parts) => parts.iter().for_each(|p| p.sources(out)),
            SetExpr::Or(_) | SetExpr::And(_) | SetExpr::Not(_) => {
                unreachable!("a checked source expression holds no logical word")
            }
        }
    }
}

/// The operands of a logical word, sources first, tests second.
fn split(parts: &[SetExpr]) -> Result<(Vec<&SetExpr>, Vec<&SetExpr>), String> {
    let mut sources = Vec::new();
    let mut tests = Vec::new();
    for part in parts {
        match part.class()? {
            Class::Test => tests.push(part),
            Class::Source | Class::Filtered => sources.push(part),
        }
    }
    Ok((sources, tests))
}

/// How to join a source and a test that names a start: label the test, and
/// join the two sources (`6-selections.md` §7, probe 4).
fn label_and_union(source: &str, test: &SetExpr) -> String {
    let text = test.text();
    let label = text
        .strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .filter(|t| {
            !t.is_empty()
                && t.chars()
                    .next()
                    .is_some_and(|c| c.is_alphabetic() || c == '_')
                && t.chars().all(|c| c.is_alphanumeric() || c == '_')
        })
        .unwrap_or("t")
        .to_string();
    format!("label the test (`@{label} {text}`) and write `{source} union #{label}`")
}

/// `#x union #y where func`: refused, `DECISIONS.md` §1 (decision 2c).
pub(crate) fn union_meets_where(union: &str, filter: &[WrittenTerm]) -> String {
    let tests = filter
        .iter()
        .map(|t| t.text.clone())
        .collect::<Vec<_>>()
        .join(" ");
    let tests = if tests.is_empty() {
        "…".to_string()
    } else {
        tests
    };
    format!("`union` and `where` meet: write `({union}) where {tests}`")
}

pub(crate) fn where_needs_a_source() -> String {
    "`where` follows a source (`#x`, `search(…)`, `loc(…)`, `all`) and filters it; a statement \
     that writes no source has no `where`: write its tests alone, or start from `all` at top \
     level (`all where func`)"
        .to_string()
}

pub(crate) fn where_takes_tests(source: &str) -> String {
    format!(
        "`where` takes the tests that filter `{source}` (a name, a type, `project(…)`, \
         `package(…)`, joined with `and`, `or`, `not`): write `{source} where func`, or drop \
         `where`"
    )
}

fn span_err(message: String, span: pest::Span<'_>) -> Error<Rule> {
    Error::new_from_span(CustomError { message }, span)
}

fn pratt() -> &'static PrattParser<Rule> {
    static PRATT: OnceLock<PrattParser<Rule>> = OnceLock::new();
    // Later `.op` calls bind tighter: union < or < and < not.  `union` and
    // the logical words never mix in a checked expression; the order only
    // decides which refusal is given.
    PRATT.get_or_init(|| {
        PrattParser::new()
            .op(Op::infix(Rule::union_kw, Assoc::Left))
            .op(Op::infix(Rule::or_kw, Assoc::Left))
            .op(Op::infix(Rule::and_kw, Assoc::Left))
            .op(Op::prefix(Rule::not_kw))
    })
}

/// Build a `( … )`: the expression in it, and the filter after its `where`,
/// each test installed as a filter of the statement.
fn build_group(ctx: &Rc<ParserContext>, group: Pair<Rule>) -> Result<SetExpr, Error<Rule>> {
    let text = group.as_str().trim().to_string();
    let mut expr: Vec<Pair<Rule>> = Vec::new();
    let mut filter: Option<Vec<WrittenTerm>> = None;
    let mut places: Vec<pest::Span> = Vec::new();
    for pair in group.clone().into_inner() {
        match (pair.as_rule(), &mut filter) {
            (Rule::where_kw, _) => filter = Some(Vec::new()),
            (_, None) => expr.push(pair),
            (_, Some(terms)) => {
                let place = crate::span::written(pair.as_span());
                let term = build_compound_filter(ctx.clone(), pair, Place::Filter)?;
                if !term.is_test() {
                    return Err(span_err(where_takes_tests(&text_of(&expr)), place));
                }
                terms.push(term);
                places.push(place);
            }
        }
    }
    if let Some(terms) = &filter {
        if let Some((at, message)) = two_of_a_kind(terms) {
            return Err(span_err(message, places[at]));
        }
    }
    let inner = build_expr(ctx, &expr)?;
    Ok(SetExpr::Group {
        inner: Box::new(inner),
        filter,
        text,
    })
}

fn text_of(pairs: &[Pair<Rule>]) -> String {
    match (pairs.first(), pairs.last()) {
        (Some(first), Some(last)) => {
            let input = first.get_input();
            input[first.as_span().start()..last.as_span().end()]
                .trim()
                .to_string()
        }
        _ => String::new(),
    }
}

fn build_expr(ctx: &Rc<ParserContext>, pairs: &[Pair<Rule>]) -> Result<SetExpr, Error<Rule>> {
    // pest's Pratt parser takes an iterator of pairs; the pairs of one
    // expression are siblings, in order.
    pratt()
        .map_primary(|primary| match primary.as_rule() {
            Rule::verb => {
                let span = Span::from_pest(primary.as_span(), ctx.source());
                let verb = construct_verb(ctx, primary)?;
                Ok(SetExpr::Atom(verb, span))
            }
            Rule::group => build_group(ctx, primary),
            rule => Err(span_err(
                format!("unexpected rule {:?} in an expression", rule),
                crate::span::written(primary.as_span()),
            )),
        })
        .map_prefix(|op, rhs| match op.as_rule() {
            Rule::not_kw => Ok(SetExpr::Not(Box::new(rhs?))),
            rule => Err(span_err(
                format!("unexpected prefix {:?}", rule),
                crate::span::written(op.as_span()),
            )),
        })
        .map_infix(|lhs, op, rhs| {
            let (lhs, rhs) = (lhs?, rhs?);
            let (make, unwrap): (
                fn(Vec<SetExpr>) -> SetExpr,
                fn(SetExpr) -> Result<Vec<SetExpr>, SetExpr>,
            ) = match op.as_rule() {
                Rule::union_kw => (SetExpr::Union, |e| match e {
                    SetExpr::Union(parts) => Ok(parts),
                    other => Err(other),
                }),
                Rule::or_kw => (SetExpr::Or, |e| match e {
                    SetExpr::Or(parts) => Ok(parts),
                    other => Err(other),
                }),
                Rule::and_kw => (SetExpr::And, |e| match e {
                    SetExpr::And(parts) => Ok(parts),
                    other => Err(other),
                }),
                rule => {
                    return Err(span_err(
                        format!("unexpected operator {:?}", rule),
                        crate::span::written(op.as_span()),
                    ))
                }
            };
            // `a union b union c` is one union of three, as `or` is one `or`.
            let mut parts = match unwrap(lhs) {
                Ok(parts) => parts,
                Err(lhs) => vec![lhs],
            };
            parts.push(rhs);
            Ok(make(parts))
        })
        .parse(pairs.iter().cloned())
}

/// Build a term that holds a source, `union` or `where`
/// ([`involves_sources`]): check it, install its sources, and say what it
/// is.  At `Place::Filter` (after a statement's `where`) a source has no
/// place: it is refused there.
pub(crate) fn build_source_term(
    ctx: Rc<ParserContext>,
    pair: Pair<Rule>,
    place: Place,
) -> Result<WrittenTerm, Error<Rule>> {
    let pest_span = crate::span::written(pair.as_span());
    let text = pest_span.as_str().to_string();
    if ctx.get_eph_ops().is_some() {
        // A `layer { }` block holds only its literals: an expression is a
        // term of it like any other.
        return Err(span_err(
            super::words::not_in_a_layer(&crate::diagnostic::Diagnostic::quote(pest_span.as_str())),
            pest_span,
        ));
    }
    let pairs: Vec<Pair<Rule>> = pair.clone().into_inner().collect();
    let expr = build_expr(&ctx, &pairs)?;
    let class = expr
        .class()
        .map_err(|message| span_err(message, pest_span))?;
    if class == Class::Test {
        // Only a `where` inside parentheses over a test gets here.
        return Err(span_err(where_needs_a_source(), pest_span));
    }
    if place == Place::Filter {
        return Err(span_err(
            format!(
                "`{}` is a source, and `where` takes tests",
                expr.unfiltered_text()
            ),
            pest_span,
        ));
    }
    let mut sources = Vec::new();
    expr.sources(&mut sources);
    let rows: Option<Vec<CompositeFilter>> =
        sources.iter().map(|(verb, _)| verb.rows_always()).collect();
    for (verb, span) in sources {
        install_verb(&ctx, verb, &span)?;
    }
    let filter = (class == Class::Filtered).then(|| expr.filter_texts());
    Ok(WrittenTerm {
        kinds: Vec::new(),
        text,
        top_or: false,
        predicate: None,
        source: Some(SourceTerm {
            text: expr.unfiltered_text(),
            bare_union: matches!(expr, SetExpr::Union(_)),
            filter,
            rows_always: rows.map(CompositeFilter::or),
        }),
    })
}

/// A test after `where` that would select on its own (a name, a glob,
/// `func("x")`, an expression one of those anchors), as the filter it says:
/// after `where` it filters the source and adds nothing of its own, so `#x
/// where "a"` is the rows of x named a, not x and every `a`.  A test that is
/// a filter already (a type word, `project(…)`, `not "a"`) is installed as
/// it is.
#[derive(Debug)]
pub(crate) struct WhereTest {
    test: Arc<dyn Verb>,
    predicate: CompositeFilter,
}

impl WhereTest {
    pub(crate) fn of(test: Arc<dyn Verb>) -> Arc<dyn Verb> {
        if test.as_selector().is_none() {
            return test;
        }
        let predicate = test
            .as_filter()
            .and_then(|f| f.get_composite_filter())
            .or_else(|| match test.as_selector()?.own_predicate() {
                super::OwnPredicate::Filter(predicate) => predicate,
                super::OwnPredicate::Opaque => None,
            });
        match predicate {
            Some(predicate) => Arc::new(WhereTest { test, predicate }),
            None => test,
        }
    }
}

impl Verb for WhereTest {
    fn name(&self) -> &str {
        self.test.name()
    }

    fn span(&self) -> pest::Span<'_> {
        self.test.span()
    }

    fn class(&self) -> super::VerbClass {
        super::VerbClass::Predicate
    }

    /// What it replaces of what its block holds is what the test writes; it
    /// holds no dimension, so nothing replaces it (one statement holds one
    /// expression of each kind).
    fn writes(&self) -> Vec<super::Dimension> {
        self.test.writes()
    }

    fn is_type_word(&self) -> bool {
        self.test.is_type_word()
    }

    fn kinds(&self) -> Vec<super::Kind> {
        self.test.kinds()
    }

    /// A name after `where` is a name the statement wrote: `{ #x where "a" }`
    /// names a start as `{ "a" }` does ([`crate::statement::role`]).
    fn has_name_constraint(&self) -> bool {
        self.test.has_name_constraint() || self.test.anchor_kind() == Some(super::AnchorKind::Name)
    }

    fn as_filter<'a>(&'a self) -> Option<&'a dyn super::Filter> {
        Some(self)
    }
}

impl super::Filter for WhereTest {
    fn get_composite_filter(&self) -> Option<CompositeFilter> {
        Some(self.predicate.clone())
    }
}

impl std::fmt::Display for WhereTest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WhereTest({})", self.test.name())
    }
}
