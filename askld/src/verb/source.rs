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
//! THE SET WORDS (`DECISIONS.md` "The set steps", stage 28; unit ST1a):
//! `union`, `minus`, `intersect`, with no precedence between two different
//! ones (parentheses), one word chaining (`minus` left to right);
//! `instances( … )` as the right side of `minus` or `intersect`; `all` in
//! braces as the left side of `minus`, what the parent relates to; a source
//! filtered in its own parentheses as an operand.  What the expression is,
//! checked, is written on the statement's command as its record
//! ([`super::SetExpression`]).  Each refusal is the owner's text of
//! 2026-12-24, with the operands as written in place of the examples'.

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
use super::set_expression::{SetExpression, SetWord};
use super::{construct_verb, install_verb, Verb};

/// What a term that is a source says of itself to the statement builder.
#[derive(Debug, Clone)]
pub(crate) struct SourceTerm {
    /// The term as written, trimmed.
    pub text: String,
    /// It is a set expression not in parentheses, with this word at its top:
    /// a `where` beside it would be read two ways.
    pub bare: Option<SetWord>,
    /// The tests of a filtered source in parentheses (`(#x where func)`),
    /// as written.
    pub filter: Option<Vec<String>>,
    /// What every row of the source is ([`Verb::rows_always`]), when every
    /// operand says.
    pub rows_always: Option<CompositeFilter>,
    /// A word of a statement written as one side of a set word (`#x symbol
    /// union #y`, `#x union @k #y`): refused by the statement builder, which
    /// sees the terms beside it.
    pub operand_word: Option<OperandWord>,
}

impl SourceTerm {
    pub(crate) fn of_verb(verb: &dyn Verb, text: String) -> Self {
        SourceTerm {
            text,
            bare: None,
            filter: None,
            rows_always: verb.rows_always(),
            operand_word: None,
        }
    }
}

/// A statement's word (`symbol`, a label definition) written as one side of
/// a set word.  The grammar reads `#x symbol union #y` as the term `#x` and
/// the term `symbol union #y`, so the side it belongs to is a neighbouring
/// term, which only the statement builder sees.
#[derive(Debug, Clone)]
pub(crate) struct OperandWord {
    pub set: SetWord,
    /// As written: `symbol`, `@k`.
    pub written: String,
    /// `symbol` (else a label definition).
    pub symbol: bool,
    /// It is the first operand (the side is the term before), or the last
    /// (the side is the term after).
    pub first: bool,
    pub last: bool,
    /// The other operands, as written, in order.
    pub others: Vec<String>,
    /// Where the word is written: the refusal stands there.
    pub place: (usize, usize),
}

impl OperandWord {
    /// The refusal, given the source terms written before and after it.
    pub(crate) fn refusal(&self, before: Option<&str>, after: Option<&str>) -> String {
        let w = self.set.word();
        let joined = |parts: Vec<String>| parts.join(&format!(" {w} "));
        // The side the word belongs to, and the whole expression without it.
        let side = match (self.first, self.last, before, after) {
            (true, _, Some(before), _) => Some((
                format!("{before} {}", self.written),
                before.to_string(),
                joined(
                    std::iter::once(before.to_string())
                        .chain(self.others.clone())
                        .collect(),
                ),
            )),
            (_, true, _, Some(after)) => Some((
                format!("{} {after}", self.written),
                after.to_string(),
                joined(
                    self.others
                        .iter()
                        .cloned()
                        .chain([after.to_string()])
                        .collect(),
                ),
            )),
            _ => None,
        };
        match (self.symbol, side) {
            (true, Some((side, operand, whole))) => format!(
                "`symbol` marks a whole statement, and `{side}` is one side of `{w}`: write \
                 `({whole}) symbol`, or label it first (`quiet @s {operand} symbol`)"
            ),
            (true, None) => format!(
                "`symbol` marks a whole statement, not one side of `{w}`: write it after the \
                 whole expression"
            ),
            (false, Some((_, _, whole))) => format!(
                "`{w}` joins sources, and `{0}` labels a statement: write it in front of its \
                 statement (`{0} {whole}`)",
                self.written
            ),
            (false, None) => format!(
                "`{w}` joins sources, and `{}` labels a statement: write it in front of its \
                 statement",
                self.written
            ),
        }
    }
}

/// The words a source can start with, as the grammar spells them: a term
/// that holds one, a set word, `instances( … )` or `where` is built here.  A
/// word is classified by its verb ([`Verb::is_source`]) once built; this
/// only decides which builder a term goes to, so it errs on the side of this
/// one, which builds every atom as the expression builder does.
const SOURCE_WORDS: [&str; 5] = ["search", "loc", "layer", "use", "all"];

/// Whether `pair` (a `compound_filter`) holds a source, a set word,
/// `instances( … )` or `where` anywhere, groups included.
pub(crate) fn involves_sources(pair: &Pair<Rule>) -> bool {
    pair.clone()
        .into_inner()
        .flatten()
        .any(|p| match p.as_rule() {
            Rule::union_kw
            | Rule::minus_kw
            | Rule::intersect_kw
            | Rule::instances_of
            | Rule::where_kw
            | Rule::use_shortcut => true,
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
    /// `( … )`, with the filter written inside it after `where`.  `operand`:
    /// it stands beside a word of an expression, so its filter is its own
    /// and was not installed on the statement.
    Group {
        inner: Box<SetExpr>,
        filter: Option<Vec<WrittenTerm>>,
        text: String,
        operand: bool,
        span: Span,
    },
    /// Operands joined by one set word, in order (a chain of one word).
    Set {
        word: SetWord,
        parts: Vec<SetExpr>,
        /// Where each word between two operands stands.
        at: Vec<Span>,
    },
    /// `instances( … )`.
    Instances {
        inner: Box<SetExpr>,
        text: String,
        span: Span,
    },
    Or(Vec<SetExpr>),
    And(Vec<SetExpr>),
    Not(Box<SetExpr>),
    /// A statement in parentheses, braces and all (`(func { "kfree" })`):
    /// no operand of a word, refused with what to write
    /// ([`statement_in_parentheses`]).  `text` as written, parentheses
    /// included; `statement` without them.
    Statement {
        text: String,
        statement: String,
        span: Span,
    },
}

/// A statement in parentheses anywhere but beside a set word: parentheses
/// group the words of one statement, and hold no statement.
pub(super) fn statement_in_parentheses(statement: &str) -> String {
    format!(
        "parentheses group words, and `{statement}` is a statement: write it as a statement \
         of its own"
    )
}

/// What an expression is, once its operands are checked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    Source,
    /// A source with its filter, in parentheses.
    Filtered,
    Test,
}

/// Why an expression is refused.
#[derive(Debug)]
enum Refusal {
    /// The message, and the words it is about when they are not the whole
    /// term.
    Says(String, Option<Span>),
    /// A statement's word as one side of a set word: the statement builder
    /// words it ([`OperandWord`]).
    Word(OperandWord),
}

impl From<String> for Refusal {
    fn from(message: String) -> Self {
        Refusal::Says(message, None)
    }
}

/// What a refusal of an operand needs to know of what stands around the
/// expression.
struct Around {
    /// The statement stands at the top level.
    top_level: bool,
    /// The braces that follow the term, as written: they are the
    /// statement's, so a test written last before them was meant as a
    /// statement.
    braces: Option<String>,
}

/// `instances( )` anywhere but the right side of `minus` or `intersect`.
fn instances_misplaced(left: &str, word: SetWord, right: &str) -> String {
    let word = match word {
        SetWord::Union => SetWord::Minus,
        other => other,
    };
    format!(
        "`instances( )` makes `minus` or `intersect` compare exact instances, and stands on \
         their right side only: write `{left} {} instances({right})`",
        word.word()
    )
}

/// The text of a test as it stands after `not`.
fn negated(test: &SetExpr) -> String {
    match test {
        SetExpr::Or(_) | SetExpr::And(_) => format!("not ({})", test.text()),
        _ => format!("not {}", test.text()),
    }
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
            SetExpr::Group { text, .. }
            | SetExpr::Instances { text, .. }
            | SetExpr::Statement { text, .. } => text.clone(),
            SetExpr::Set { word, parts, .. } => joined(parts, &format!(" {} ", word.word())),
            SetExpr::Or(parts) => joined(parts, " or "),
            SetExpr::And(parts) => joined(parts, " and "),
            SetExpr::Not(inner) => format!("not {}", inner.text()),
        }
    }

    /// The text of the operands `parts` joined by `word`, in parentheses
    /// when there are two or more.
    fn side(parts: &[SetExpr], word: SetWord) -> String {
        let text = parts
            .iter()
            .map(|p| p.text())
            .collect::<Vec<_>>()
            .join(&format!(" {} ", word.word()));
        if parts.len() > 1 {
            format!("({text})")
        } else {
            text
        }
    }

    /// The statement word this atom is, when it is one that marks or labels
    /// a whole statement: `symbol`, a label definition.
    fn statement_word(&self) -> Option<(bool, String, (usize, usize))> {
        match self {
            SetExpr::Atom(verb, span) => {
                let written = (span.as_str().trim().to_string(), (span.start(), span.end()));
                match verb.name() {
                    "symbol" => Some((true, written.0, written.1)),
                    "label" => Some((false, written.0, written.1)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The expression, checked: a set word takes sources, a logical word
    /// tests, and `where` a source.
    fn class(&self, around: &Around) -> Result<Class, Refusal> {
        match self {
            SetExpr::Atom(verb, _) => Ok(if verb.is_source() {
                Class::Source
            } else {
                Class::Test
            }),
            SetExpr::Instances { inner, span, .. } => Err(Refusal::Says(
                instances_misplaced("#a", SetWord::Minus, &inner.text()),
                Some(span.clone()),
            )),
            SetExpr::Statement {
                statement, span, ..
            } => Err(Refusal::Says(
                statement_in_parentheses(statement),
                Some(span.clone()),
            )),
            SetExpr::Not(inner) => match inner.class(around)? {
                Class::Test => Ok(Class::Test),
                _ => Err(format!("`not` takes a test, and `{}` is a source", inner.text()).into()),
            },
            SetExpr::Or(parts) => {
                let (sources, tests) = split(parts, around)?;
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
                }
                .into())
            }
            SetExpr::And(parts) => {
                let (sources, tests) = split(parts, around)?;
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
                    )
                    .into()),
                }
            }
            SetExpr::Set { word, parts, .. } => Self::class_of_set(*word, parts, around),
            SetExpr::Group {
                inner,
                filter: None,
                ..
            } => inner.class(around),
            SetExpr::Group {
                inner,
                filter: Some(terms),
                ..
            } => {
                let class = inner.class(around)?;
                if let SetExpr::Set { word, .. } = **inner {
                    return Err(set_meets_where(word, &inner.text(), terms).into());
                }
                match class {
                    Class::Test => Err(where_needs_a_source().into()),
                    Class::Filtered => Err(format!(
                        "one `where` per statement: write `{} where {}`",
                        inner.unfiltered_text(),
                        inner
                            .filter_texts()
                            .into_iter()
                            .chain(terms.iter().map(|t| t.text.clone()))
                            .collect::<Vec<_>>()
                            .join(" ")
                    )
                    .into()),
                    Class::Source if terms.is_empty() => {
                        Err(where_takes_tests(&inner.text()).into())
                    }
                    Class::Source => Ok(Class::Filtered),
                }
            }
        }
    }

    /// The operands of one set word, checked.
    fn class_of_set(word: SetWord, parts: &[SetExpr], around: &Around) -> Result<Class, Refusal> {
        let w = word.word();
        // No source at all: tests that meant `or`.
        if word == SetWord::Union
            && parts
                .iter()
                .all(|p| p.statement_word().is_none() && p.class(around).ok() == Some(Class::Test))
        {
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
            )
            .into());
        }
        let first_source = parts
            .iter()
            .find(|p| p.class(around).ok() == Some(Class::Source))
            .map(|p| p.text());
        let last = parts.len() - 1;
        for (i, part) in parts.iter().enumerate() {
            if let Some((symbol, written, place)) = part.statement_word() {
                return Err(Refusal::Word(OperandWord {
                    set: word,
                    written,
                    symbol,
                    first: i == 0,
                    last: i == last,
                    others: parts
                        .iter()
                        .enumerate()
                        .filter(|(j, _)| *j != i)
                        .map(|(_, p)| p.text())
                        .collect(),
                    place,
                }));
            }
            // `instances( )`: the right side of `minus` or `intersect` only.
            let part = match part {
                SetExpr::Instances { inner, .. } => {
                    if word == SetWord::Union || i == 0 {
                        let (left, right) = match (word, i) {
                            // Written on the left: the mark moves to the right.
                            (SetWord::Minus | SetWord::Intersect, 0) => {
                                (inner.text(), Self::side(&parts[1..], word))
                            }
                            _ => {
                                let others: Vec<String> = parts
                                    .iter()
                                    .enumerate()
                                    .filter(|(j, _)| *j != i)
                                    .map(|(_, p)| p.text())
                                    .collect();
                                let left = if others.len() > 1 {
                                    format!("({})", others.join(&format!(" {w} ")))
                                } else {
                                    others.concat()
                                };
                                (left, inner.text())
                            }
                        };
                        return Err(Refusal::Says(
                            instances_misplaced(&left, word, &right),
                            parts[i].place(),
                        ));
                    }
                    &**inner
                }
                part => part,
            };
            // A statement in parentheses, as one written last before the
            // statement's braces (below): labelled, it is an operand.
            if let SetExpr::Statement {
                statement, span, ..
            } = part
            {
                let with_label = parts
                    .iter()
                    .enumerate()
                    .map(|(j, p)| if j == i { "#k".to_string() } else { p.text() })
                    .collect::<Vec<_>>()
                    .join(&format!(" {w} "));
                return Err(Refusal::Says(
                    format!(
                        "`{w}` joins sources, and `{statement}` is a statement: label it \
                         (`quiet @k {statement}`) and write `{with_label}`"
                    ),
                    Some(span.clone()),
                ));
            }
            match part.class(around)? {
                Class::Source | Class::Filtered => {}
                Class::Test => {
                    // The test written last before the statement's braces
                    // was meant as a statement.
                    if let (true, Some(braces)) = (i == last && i > 0, &around.braces) {
                        let statement = format!("{} {braces}", part.text());
                        return Err(Refusal::Says(
                            format!(
                                "`{w}` joins sources, and `{statement}` is a statement: label \
                                 it (`quiet @k {statement}`) and write `{} {w} #k`",
                                Self::side(&parts[..i], word)
                            ),
                            part.place(),
                        ));
                    }
                    let test = part.text();
                    let message = match (word, i) {
                        (SetWord::Union, _) => {
                            let source = first_source.clone().unwrap_or_else(|| "#x".to_string());
                            if part.names_a_start() {
                                label_and_union(&source, part)
                            } else {
                                format!("write `{source} where {test}`")
                            }
                        }
                        (SetWord::Minus, 0) => {
                            let right = Self::side(&parts[1..], word);
                            if around.top_level {
                                format!("write `(all where {test}) minus {right}`")
                            } else {
                                format!("write `(all minus {right}) where {test}`")
                            }
                        }
                        (SetWord::Minus, _) => format!(
                            "write `{} where {}`",
                            Self::side(&parts[..i], word),
                            negated(part)
                        ),
                        (SetWord::Intersect, 0) => {
                            format!("write `{} where {test}`", Self::side(&parts[1..], word))
                        }
                        (SetWord::Intersect, _) => {
                            format!("write `{} where {test}`", Self::side(&parts[..i], word))
                        }
                    };
                    // `union`'s refusal stands at its term, as it did
                    // before the other set words.
                    let place = match word {
                        SetWord::Union => None,
                        _ => part.place(),
                    };
                    return Err(Refusal::Says(
                        format!("`{w}` joins sources, and `{test}` is a test: {message}"),
                        place,
                    ));
                }
            }
        }
        Ok(Class::Source)
    }

    /// Where it is written, for a refusal that stands at it: an atom, a
    /// group, `instances( … )`.
    fn place(&self) -> Option<Span> {
        match self {
            SetExpr::Atom(_, span)
            | SetExpr::Group { span, .. }
            | SetExpr::Instances { span, .. }
            | SetExpr::Statement { span, .. } => Some(span.clone()),
            _ => None,
        }
    }

    /// The first `all` that stands anywhere but as the left side of `minus`
    /// (`allowed`: this expression is that left side).
    fn misplaced_all(&self, allowed: bool) -> Option<Span> {
        match self {
            SetExpr::Atom(verb, span) => {
                (!allowed && verb.is_source() && verb.name() == "all").then(|| span.clone())
            }
            SetExpr::Group { inner, .. } => inner.misplaced_all(allowed),
            SetExpr::Set { word, parts, .. } => parts
                .iter()
                .enumerate()
                .find_map(|(i, p)| p.misplaced_all(*word == SetWord::Minus && i == 0)),
            SetExpr::Instances { inner, .. } | SetExpr::Not(inner) => inner.misplaced_all(false),
            SetExpr::Or(parts) | SetExpr::And(parts) => {
                parts.iter().find_map(|p| p.misplaced_all(false))
            }
            SetExpr::Statement { .. } => None,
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
                operand: false,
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
            SetExpr::Group { inner, .. } | SetExpr::Instances { inner, .. } => inner.sources(out),
            SetExpr::Set { parts, .. } => parts.iter().for_each(|p| p.sources(out)),
            SetExpr::Or(_) | SetExpr::And(_) | SetExpr::Not(_) | SetExpr::Statement { .. } => {
                unreachable!("a checked source expression holds no logical word nor statement")
            }
        }
    }

    /// The record of a checked source expression ([`SetExpression`]).
    fn record(&self, top_level: bool) -> SetExpression {
        match self {
            SetExpr::Atom(verb, span) => SetExpression::Operand {
                at: verb.span().start(),
                text: span.as_str().trim().to_string(),
                all_in_braces: !top_level && verb.name() == "all",
            },
            SetExpr::Group {
                inner,
                filter: Some(terms),
                operand: true,
                text,
                ..
            } => SetExpression::Filtered {
                inner: Box::new(inner.record(top_level)),
                filter: terms.iter().filter_map(|t| t.predicate.clone()).collect(),
                text: text.clone(),
            },
            SetExpr::Group { inner, .. } | SetExpr::Instances { inner, .. } => {
                inner.record(top_level)
            }
            SetExpr::Set { word, parts, at } => {
                let mut parts = parts.iter();
                let first = parts.next().expect("a set word joins two operands");
                let mut left = first.record(top_level);
                for (part, at) in parts.zip(at) {
                    let instances = matches!(part, SetExpr::Instances { .. });
                    left = SetExpression::Step {
                        word: *word,
                        at: at.clone(),
                        left: Box::new(left),
                        right: Box::new(part.record(top_level)),
                        instances,
                    };
                }
                left
            }
            SetExpr::Or(_) | SetExpr::And(_) | SetExpr::Not(_) | SetExpr::Statement { .. } => {
                unreachable!("a checked source expression holds no logical word nor statement")
            }
        }
    }
}

/// The operands of a logical word, sources first, tests second.
fn split<'e>(
    parts: &'e [SetExpr],
    around: &Around,
) -> Result<(Vec<&'e SetExpr>, Vec<&'e SetExpr>), Refusal> {
    let mut sources = Vec::new();
    let mut tests = Vec::new();
    for part in parts {
        match part.class(around)? {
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

/// `#x minus #y where func`: refused, `DECISIONS.md` §1 (decision 2c).
pub(crate) fn set_meets_where(word: SetWord, expression: &str, filter: &[WrittenTerm]) -> String {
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
    format!(
        "`{}` and `where` meet: write `({expression}) where {tests}`",
        word.word()
    )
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

/// `all` in braces anywhere but the left side of `minus`.
pub(crate) fn all_in_braces() -> String {
    "`all` in braces is what the parent relates to, and is written only left of `minus`: \
     write its tests alone (`{ func }`)"
        .to_string()
}

fn span_err(message: String, span: pest::Span<'_>) -> Error<Rule> {
    Error::new_from_span(CustomError { message }, span)
}

fn set_word(rule: Rule) -> Option<SetWord> {
    match rule {
        Rule::union_kw => Some(SetWord::Union),
        Rule::minus_kw => Some(SetWord::Minus),
        Rule::intersect_kw => Some(SetWord::Intersect),
        _ => None,
    }
}

fn pratt() -> &'static PrattParser<Rule> {
    static PRATT: OnceLock<PrattParser<Rule>> = OnceLock::new();
    // Later `.op` calls bind tighter: the set words < or < and < not.  The
    // set words share one level: two different ones meet, and are refused
    // there, whichever comes first.  A set word and the logical words never
    // mix in a checked expression; the order only decides which refusal is
    // given.
    PRATT.get_or_init(|| {
        PrattParser::new()
            .op(Op::infix(Rule::union_kw, Assoc::Left)
                | Op::infix(Rule::minus_kw, Assoc::Left)
                | Op::infix(Rule::intersect_kw, Assoc::Left))
            .op(Op::infix(Rule::or_kw, Assoc::Left))
            .op(Op::infix(Rule::and_kw, Assoc::Left))
            .op(Op::prefix(Rule::not_kw))
    })
}

/// Build a `( … )`: the expression in it, and the filter after its `where`.
/// The filter of the expression's head is installed as a filter of the
/// statement; the filter of an `operand` (a group beside a word of an
/// expression) is its own, built where nothing installs it on the
/// statement, and kept in the record.
fn build_group(
    ctx: &Rc<ParserContext>,
    group: Pair<Rule>,
    operand: bool,
) -> Result<SetExpr, Error<Rule>> {
    let text = group.as_str().trim().to_string();
    let span = Span::from_pest(crate::span::written(group.as_span()), ctx.source());
    let inside: Vec<Pair<Rule>> = group.clone().into_inner().collect();
    if inside.iter().any(|p| p.as_rule() == Rule::scope) {
        // Nothing in it is built: it is refused whole, with its siblings.
        return Ok(SetExpr::Statement {
            text,
            statement: text_of(&inside),
            span,
        });
    }
    let mut expr: Vec<Pair<Rule>> = Vec::new();
    let mut filter: Option<Vec<WrittenTerm>> = None;
    let mut places: Vec<pest::Span> = Vec::new();
    let filter_ctx = if operand {
        ParserContext::derive(ctx.clone(), Span::from_pest(group.as_span(), ctx.source()))
    } else {
        ctx.clone()
    };
    for pair in group.clone().into_inner() {
        match (pair.as_rule(), &mut filter) {
            (Rule::where_kw, _) => filter = Some(Vec::new()),
            (_, None) => expr.push(pair),
            (_, Some(terms)) => {
                let place = crate::span::written(pair.as_span());
                let term = build_compound_filter(filter_ctx.clone(), pair, Place::Filter)?;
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
    let inner = build_expr(ctx, &expr, operand)?;
    Ok(SetExpr::Group {
        inner: Box::new(inner),
        filter,
        text,
        operand,
        span,
    })
}

pub(super) fn text_of(pairs: &[Pair<Rule>]) -> String {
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

/// The expression of `pairs`.  `operand`: it stands beside a word of an
/// enclosing expression; a group in it is an operand when that holds or a
/// word joins it here.
fn build_expr(
    ctx: &Rc<ParserContext>,
    pairs: &[Pair<Rule>],
    operand: bool,
) -> Result<SetExpr, Error<Rule>> {
    let operand = operand || pairs.len() > 1;
    // pest's Pratt parser takes an iterator of pairs; the pairs of one
    // expression are siblings, in order.
    pratt()
        .map_primary(|primary| match primary.as_rule() {
            Rule::verb => {
                let span = Span::from_pest(primary.as_span(), ctx.source());
                let verb = construct_verb(ctx, primary)?;
                Ok(SetExpr::Atom(verb, span))
            }
            Rule::group => build_group(ctx, primary, operand),
            Rule::instances_of => {
                let text = primary.as_str().trim().to_string();
                let span = Span::from_pest(crate::span::written(primary.as_span()), ctx.source());
                let inner: Vec<Pair<Rule>> = primary
                    .into_inner()
                    .filter(|p| p.as_rule() != Rule::instances_kw)
                    .collect();
                Ok(SetExpr::Instances {
                    inner: Box::new(build_expr(ctx, &inner, true)?),
                    text,
                    span,
                })
            }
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
            if let Some(word) = set_word(op.as_rule()) {
                let at = Span::from_pest(op.as_span(), ctx.source());
                return match lhs {
                    // `a minus b minus c` is one chain, read left to right.
                    SetExpr::Set {
                        word: lhs_word,
                        mut parts,
                        at: mut words,
                    } if lhs_word == word => {
                        parts.push(rhs);
                        words.push(at);
                        Ok(SetExpr::Set {
                            word,
                            parts,
                            at: words,
                        })
                    }
                    // Two different set words: no precedence between them.
                    SetExpr::Set {
                        word: lhs_word,
                        parts,
                        ..
                    } => {
                        let (last, before) = parts.split_last().expect("two operands");
                        let before = before
                            .iter()
                            .map(|p| p.text())
                            .collect::<Vec<_>>()
                            .join(&format!(" {} ", lhs_word.word()));
                        let (w1, w2) = (lhs_word.word(), word.word());
                        let (m, r) = (last.text(), rhs.text());
                        Err(span_err(
                            format!(
                                "`{w1}` and `{w2}` meet: write `({before} {w1} {m}) {w2} {r}` \
                                 or `{before} {w1} ({m} {w2} {r})`"
                            ),
                            crate::span::written(op.as_span()),
                        ))
                    }
                    lhs => Ok(SetExpr::Set {
                        word,
                        parts: vec![lhs, rhs],
                        at: vec![at],
                    }),
                };
            }
            let (make, unwrap): (
                fn(Vec<SetExpr>) -> SetExpr,
                fn(SetExpr) -> Result<Vec<SetExpr>, SetExpr>,
            ) = match op.as_rule() {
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
            // `a or b or c` is one `or` of three.
            let mut parts = match unwrap(lhs) {
                Ok(parts) => parts,
                Err(lhs) => vec![lhs],
            };
            parts.push(rhs);
            Ok(make(parts))
        })
        .parse(pairs.iter().cloned())
}

/// Build a term that holds a source, a set word, `instances( … )` or
/// `where` ([`involves_sources`]): check it, install its sources, write its
/// record on the statement, and say what it is.  At `Place::Filter` (after a
/// statement's `where`) a source has no place: it is refused there.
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
    let expr = build_expr(&ctx, &pairs, false)?;
    let top_level = ctx.statement_is_top_level();
    if let Some(all) = expr.misplaced_all(false).filter(|_| !top_level) {
        return Err(span_err(all_in_braces(), all.as_pest_span()));
    }
    let around = Around {
        top_level,
        braces: crate::parser::braces_after(pair.get_input(), pest_span.end()),
    };
    let class = match expr.class(&around) {
        Ok(class) => class,
        Err(Refusal::Says(message, place)) => {
            return Err(match place {
                Some(place) => span_err(message, place.as_pest_span()),
                None => span_err(message, pest_span),
            })
        }
        Err(Refusal::Word(word)) => {
            // The statement builder refuses it, with the terms beside it.
            return Ok(WrittenTerm {
                kinds: Vec::new(),
                text: text.trim().to_string(),
                top_or: false,
                predicate: None,
                source: Some(SourceTerm {
                    text: expr.text(),
                    bare: None,
                    filter: None,
                    rows_always: None,
                    operand_word: Some(word),
                }),
            });
        }
    };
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
    ctx.write_set_expression(
        expr.record(top_level),
        Span::from_pest(pest_span, ctx.source()),
    );
    let filter = (class == Class::Filtered).then(|| expr.filter_texts());
    Ok(WrittenTerm {
        kinds: Vec::new(),
        text,
        top_or: false,
        predicate: None,
        source: Some(SourceTerm {
            text: expr.unfiltered_text(),
            bare: match &expr {
                SetExpr::Set { word, .. } => Some(*word),
                _ => None,
            },
            filter,
            rows_always: rows.map(CompositeFilter::or),
            operand_word: None,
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
