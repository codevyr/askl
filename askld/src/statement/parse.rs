use crate::command::LabeledStatements;
use crate::execution_state::{DependencyRole, StatementDependency, StatementDependent};
use crate::hierarchy::Hierarchy;
use crate::parser::Rule;
use crate::parser_context::ParserContext;
use crate::scope::{build_scope, EmptyScope, Scope};
use crate::span::Span;
use crate::verb::{
    build_compound_filter, never_matches, set_meets_where, two_of_a_kind, where_needs_a_source,
    where_takes_tests, Place, WrittenTerm,
};
use index::db_diesel::CompositeFilter;
use pest::error::Error;
use std::collections::HashMap;
use std::rc::Rc;

use super::{ChildKind, Statement};

/// Build the statement `pair` and, through [`build_scope`], the statements of
/// its braces.
///
/// THE RECURSION'S FRAME IS SMALL.  This function is on the stack once per
/// level of braces, while the levels below are built, so it holds only what
/// the statement read before its braces ([`Head`]): the reading of its terms
/// ([`read_terms`]) and the rest of it ([`finish_statement`]) each have a
/// frame of their own, of several KiB in a debug build, that is gone before
/// the braces are built or not there yet.  A query nested
/// `MAX_NESTING_DEPTH` deep is built in all_tests's
/// `a_query_at_the_nesting_limit_runs`.
pub fn build_statement(
    ctx: Rc<ParserContext>,
    pair: pest::iterators::Pair<Rule>,
) -> Result<Rc<Statement>, Error<Rule>> {
    let (head, braces, rest) = read_terms(ctx, pair)?;
    let mut scope: Rc<dyn Scope> = Rc::new(EmptyScope::new());
    if let Some(braces) = braces {
        // The statements of the braces are reached from this one as each
        // says, or as a `context` line of the braces or around them says
        // (`ParserContext::braces_relationship`).
        scope = build_scope(head.sub_ctx.clone(), braces)?;
        // Discard ghost children from layer scope — ops already collected
        if head.sub_ctx.get_eph_ops().is_some() {
            scope = Rc::new(EmptyScope::new());
        }
    }
    finish_statement(head, rest, scope)
}

/// What a statement read before its braces, for [`finish_statement`].
struct Head<'i> {
    statement_span: Span,
    context_line: bool,
    top_level: bool,
    sub_ctx: Rc<ParserContext>,
    last_verb_end: Option<usize>,
    scope_has_real_children: bool,
    scope_built: bool,
    terms: Vec<WrittenTerm>,
    places: Vec<pest::Span<'i>>,
    placed: Vec<Placed>,
    wheres: Vec<pest::Span<'i>>,
    first_term: Option<usize>,
    some_at: Vec<usize>,
    says_some: bool,
}

/// Read the terms of statement `pair` up to its braces, refusing what they
/// refuse before the braces are built; give back what was read, the braces,
/// and what follows them.
#[allow(clippy::type_complexity)]
fn read_terms<'i>(
    ctx: Rc<ParserContext>,
    pair: pest::iterators::Pair<'i, Rule>,
) -> Result<
    (
        Head<'i>,
        Option<pest::iterators::Pair<'i, Rule>>,
        pest::iterators::Pairs<'i, Rule>,
    ),
    Error<Rule>,
> {
    crate::parser::refuse_too_many_terms(&pair)?;
    let statement_span = Span::from_pest(pair.as_span(), ctx.source());
    let context_line = is_context_line(&pair);
    if !context_line {
        refuse_context_after_a_term(&pair)?;
    }
    let mut iter = pair.into_inner();
    let top_level = ctx.is_top_level_block();
    let sub_ctx = ParserContext::derive(ctx, statement_span.clone());
    if context_line {
        sub_ctx.mark_context_line();
    }
    let mut braces = None;

    let mut last_verb_end: Option<usize> = None;
    let mut scope_has_real_children = false;
    let mut scope_built = false;
    // The statement's terms so far, where each stands, and where it stands
    // to the `where` (`Placed`).
    let mut terms: Vec<WrittenTerm> = Vec::new();
    let mut places: Vec<pest::Span> = Vec::new();
    let mut placed: Vec<Placed> = Vec::new();
    let mut wheres: Vec<pest::Span> = Vec::new();
    let mut phase = Placed::BeforeWhere;
    let mut first_term: Option<usize> = None;
    // Where `some ` would go in the braces, for the top-level refusal
    // (`anchor::Written`).
    let mut some_at: Vec<usize> = Vec::new();
    let mut says_some = false;

    for pair in iter.by_ref() {
        if pair.as_rule() != Rule::scope && first_term.is_none() {
            first_term = Some(pair.as_span().start());
        }
        match pair.as_rule() {
            Rule::where_kw => {
                last_verb_end = Some(pair.as_span().end());
                wheres.push(pair.as_span());
                phase = Placed::Filter;
            }
            Rule::compound_filter => {
                last_verb_end = Some(pair.as_span().end());
                let term_span = crate::span::written(pair.as_span());
                let place = match phase {
                    Placed::Filter => Place::Filter,
                    Placed::BeforeWhere | Placed::AfterFilter => Place::Head,
                };
                let term = build_compound_filter(sub_ctx.clone(), pair, place)?;
                // The filter ends at the first word that is no test.
                if phase == Placed::Filter && !term.is_test() {
                    phase = Placed::AfterFilter;
                }
                terms.push(term);
                places.push(term_span);
                placed.push(phase);
            }
            Rule::scope => {
                if context_line {
                    return Err(Error::new_from_span(
                        pest::error::ErrorVariant::CustomError {
                            message: "a `context` line has no braces: its words hold for \
                                      every statement of its block; write them after \
                                      `context` on one line, and the statements as \
                                      statements of their own"
                                .to_string(),
                        },
                        pair.as_span(),
                    ));
                }
                refuse_what_sources_refuse(&terms, &places, &placed, &wheres)?;
                refuse_two_of_a_kind(&terms, &places)?;
                if top_level {
                    refuse_a_word_with_no_parent(&sub_ctx, &places, Some(&pair))?;
                }
                // Braces that hold only `context` lines are empty braces.
                scope_has_real_children = pair
                    .clone()
                    .into_inner()
                    .any(|statement| !is_context_line(&statement));
                for child in pair.clone().into_inner() {
                    if is_context_line(&child) {
                        continue;
                    }
                    // `some ` goes in front of a statement that says
                    // nothing of how it selects its parent: not one that
                    // says `some` already, nor one written with `forced`
                    // or `no`, which select it in ways of their own.
                    match first_word(&child).as_deref() {
                        Some("some") => says_some = true,
                        Some("forced") | Some("no") => {}
                        _ => some_at.push(child.as_span().start()),
                    }
                }
                if !scope_has_real_children {
                    // Into the empty braces, after the `{`.
                    some_at.push(pair.as_span().start() + 1);
                }
                scope_built = true;
                braces = Some(pair);
                break;
            }
            _ => Err(Error::new_from_span(
                pest::error::ErrorVariant::ParsingError {
                    positives: vec![Rule::compound_filter, Rule::scope],
                    negatives: vec![pair.as_rule()],
                },
                pair.as_span(),
            ))?,
        }
    }
    let head = Head {
        statement_span,
        context_line,
        top_level,
        sub_ctx,
        last_verb_end,
        scope_has_real_children,
        scope_built,
        terms,
        places,
        placed,
        wheres,
        first_term,
        some_at,
        says_some,
    };
    Ok((head, braces, iter))
}

/// The rest of statement `head`, once its braces are built into `scope`:
/// `rest` is what followed the braces.
fn finish_statement(
    head: Head<'_>,
    mut rest: pest::iterators::Pairs<'_, Rule>,
    scope: Rc<dyn Scope>,
) -> Result<Rc<Statement>, Error<Rule>> {
    let Head {
        statement_span,
        context_line,
        top_level,
        sub_ctx,
        last_verb_end,
        scope_has_real_children,
        scope_built,
        terms,
        places,
        placed,
        wheres,
        first_term,
        some_at,
        says_some,
    } = head;
    if let Some(pair) = rest.next() {
        return Err(Error::new_from_span(
            pest::error::ErrorVariant::CustomError {
                message: format!("Unexpected token after scope: {}", pair),
            },
            pair.as_span(),
        ));
    }
    refuse_what_sources_refuse(&terms, &places, &placed, &wheres)?;
    refuse_two_of_a_kind(&terms, &places)?;
    if top_level && !scope_built {
        refuse_a_word_with_no_parent(&sub_ctx, &places, None)?;
    }

    // `quiet` (decision 23): a top-level statement computed and not drawn,
    // the word in front of it.
    let quiet = match sub_ctx.quiet() {
        None => false,
        Some(place) if !top_level => {
            return Err(Error::new_from_span(
                pest::error::ErrorVariant::CustomError {
                    message: "`quiet` marks a top-level statement as computed but not drawn; \
                              a statement in braces is part of its parent's answer"
                        .to_string(),
                },
                place.as_pest_span(),
            ));
        }
        Some(place) if first_term != Some(place.start()) => {
            return Err(Error::new_from_span(
                pest::error::ErrorVariant::CustomError {
                    message: "`quiet` is written in front of its statement: `quiet …`".to_string(),
                },
                place.as_pest_span(),
            ));
        }
        Some(_) => true,
    };

    // `forced` makes the statement a drawn child: the line from its parent
    // is the query's.  A top-level statement has no parent to draw from.
    let forced = sub_ctx.forced();
    let selects = sub_ctx.selects();
    let kind = match (&forced, &selects) {
        (Some((_, place)), _) if top_level => {
            return Err(Error::new_from_span(
                pest::error::ErrorVariant::CustomError {
                    message: "`forced` draws a line from its parent, and a top-level \
                              statement has none: write it inside the braces of the \
                              statement to draw from (`\"p\" { forced \"x\" }`)"
                        .to_string(),
                },
                place.as_pest_span(),
            ));
        }
        // `some` (decision 7) and `no` (`DECISIONS.md` §4j): the word in
        // front of the statement says how it selects its parent.  On a
        // top-level statement it is refused below, once the statement's
        // words are known.
        //
        // OPEN (L4): `some` beside `forced` is refused (one makes the
        // statement required, the other draws a line that requires nothing);
        // the decisions are silent.  `no` beside `forced` is refused alike
        // (the owner's text, 2026-12-23).
        (Some(_), Some((word, place))) => {
            return Err(Error::new_from_span(
                pest::error::ErrorVariant::CustomError {
                    message: format!(
                        "`{}` {}, and a line drawn by `forced` requires nothing: keep one",
                        word.word(),
                        word.clause()
                    ),
                },
                place.as_pest_span(),
            ));
        }
        // In front means before the statement's own words: its mode
        // (`unnest`, `nested`) may stand before it, as `unnest no calls func`
        // (`DECISIONS.md` §4j choice 11) and `unnest some calls func` are
        // written, since the mode says which symbols take part in the line
        // the word tests.
        (None, Some((word, place))) if in_front(&terms, &places) != Some(place.start()) => {
            return Err(Error::new_from_span(
                pest::error::ErrorVariant::CustomError {
                    message: format!(
                        "`{0}` is written in front of its statement: `{0} …`",
                        word.word()
                    ),
                },
                place.as_pest_span(),
            ));
        }
        (Some((line, _)), None) => ChildKind::Drawn(line.clone()),
        // OPEN (L4), both readings taken from law 9 of `1-semantics.md` ("the
        // parent relates to at least one symbol of S, whatever S names"):
        // `some` in front of a statement that names a start already says
        // what the statement says, and is accepted (`{ some "a" }` is
        // `{ "a" }`); `some` with nothing else (`"p" { some }`) is accepted:
        // p is kept only if it relates to anything.  `no` with nothing else
        // (`"p" { no }`) keeps p only if it relates to nothing.
        (None, Some((word, _))) if !top_level => word.kind(),
        (None, _) => ChildKind::Plain,
    };

    // The statement's relationship to its parent is its block's, in the
    // record beside the command.
    let (mut command, context) = sub_ctx.command(statement_span.clone());
    command.set_shape(
        last_verb_end.map(|end| {
            statement_span
                .sub_span(statement_span.start(), end)
                .trimmed()
        }),
        scope_has_real_children,
    );
    if let ChildKind::Drawn(line) = &kind {
        refuse_a_word_beside_forced(&sub_ctx, line, &command)?;
    }
    let mode = command.traversal_mode();
    let statement = Statement::new_full(
        command,
        context,
        scope.clone(),
        mode,
        kind,
        quiet,
        sub_ctx.symbol().is_some(),
        context_line,
    );
    scope.set_parent(Rc::downgrade(&statement));
    if let Some((_, place)) = &forced {
        statement.set_forced_word(place.clone());
    }

    // A top-level statement, with its children, starts from something
    // definite somewhere, and so does a drawn one (`anchor`).  The refusal
    // is made here, where what was written is known, and given when the
    // query runs: a query is parsed by itself too (the editor's checks, the
    // parser's tests), and what it starts from is a question of running it.
    if top_level && !context_line {
        let source_text = sub_ctx.source();
        let source: &str = &source_text;
        let first_test = terms
            .iter()
            .zip(&places)
            .find(|(term, _)| term.is_test())
            .map(|(_, place)| place.start());
        let start = match sub_ctx.quiet() {
            Some(place) => place.end(),
            None => statement_span.start(),
        };
        // Left out of every offer, with the space after it: `some`.
        let with_gap = |from: usize, to: usize| {
            let rest = &source[to..];
            (from, to - from + rest.len() - rest.trim_start().len())
        };
        let drops: Vec<(usize, usize)> = selects
            .iter()
            .map(|(_, place)| with_gap(place.start(), place.end()))
            .collect();
        let written = super::anchor::Written {
            span: (statement_span.start(), statement_span.end()),
            first_test,
            start,
            some_at,
            says_some,
            drops,
        };
        // OPEN (L4): the roadmap offers `some` for a top-level statement
        // that starts from nothing definite; a top-level statement has no
        // parent to require it, so `some` written on one is refused,
        // and the `some` the refusal of `anchor` offers stands in front of
        // the statements of the braces of `all where …`.
        if let Some((word, place)) = &selects {
            return Err(super::anchor::selects_with_no_parent(
                *word,
                statement.names_a_start(),
                &written,
                source,
                place.as_pest_span(),
            ));
        }
        if !super::anchor::tree_names_a_start(&statement) {
            statement.refuse_when_run(super::anchor::starts_from_nothing(
                &statement, &written, source,
            ));
        }
    }
    if matches!(statement.kind(), ChildKind::Drawn(_))
        && !super::anchor::tree_names_a_start(&statement)
    {
        statement.refuse_when_run(super::anchor::drawn_starts_from_nothing(&statement));
    }
    // What stands inside `no` and would do nothing there is refused, at
    // its words (`DECISIONS.md` §4j choice 6).
    if matches!(statement.kind(), ChildKind::No) {
        super::under_no::refuse_what_does_nothing(&statement)?;
    }

    Ok(statement)
}

/// Whether `statement` is a `context` line: its first word is `context`.
/// Asked before any of its words is built, so that the words know where
/// they stand, and by the parser to build every `context` line of the query
/// before its statements (`crate::parser`).
pub(crate) fn is_context_line(statement: &pest::iterators::Pair<Rule>) -> bool {
    statement
        .clone()
        .into_inner()
        .next()
        .is_some_and(|term| begins_with_context(&term))
}

/// The first word of `statement` as written: the word of a generic verb
/// (`some`, `context`, `func`, …) or `forced`; `None` for a name, a label,
/// braces.
/// Where a word written in front of its statement (`some`, `no`) stands:
/// the first term that is not the statement's mode word (`unnest`,
/// `nested`).
fn in_front(terms: &[WrittenTerm], places: &[pest::Span]) -> Option<usize> {
    terms
        .iter()
        .zip(places)
        .find(|(term, _)| term.text != "unnest" && term.text != "nested")
        .map(|(_, place)| place.start())
}

/// The first word of a statement after its mode word ([`in_front`]).
fn first_word(statement: &pest::iterators::Pair<Rule>) -> Option<String> {
    let word = |term: pest::iterators::Pair<Rule>| -> Option<String> {
        let atom = Some(term)
            .filter(|term| term.as_rule() == Rule::compound_filter)?
            .into_inner()
            .next()
            .filter(|atom| atom.as_rule() == Rule::verb)?
            .into_inner()
            .next()?;
        match atom.as_rule() {
            Rule::forced_verb => Some("forced".to_string()),
            Rule::generic_verb => atom
                .into_inner()
                .next()
                .filter(|ident| ident.as_rule() == Rule::ident)
                .map(|ident| ident.as_str().to_string()),
            _ => None,
        }
    };
    let mut terms = statement.clone().into_inner();
    loop {
        let first = word(terms.next()?);
        if !matches!(first.as_deref(), Some("unnest") | Some("nested")) {
            return first;
        }
    }
}

/// Whether a term of a statement begins with the word `context`.
fn begins_with_context(term: &pest::iterators::Pair<Rule>) -> bool {
    Some(term.clone())
        .filter(|term| term.as_rule() == Rule::compound_filter)
        .and_then(|term| term.into_inner().next())
        .filter(|atom| atom.as_rule() == Rule::verb)
        .and_then(|verb| verb.into_inner().next())
        .filter(|verb| verb.as_rule() == Rule::generic_verb)
        .and_then(|verb| verb.into_inner().next())
        .is_some_and(|ident| ident.as_rule() == Rule::ident && ident.as_str() == "context")
}

/// `context` BEGINS ITS LINE.  A term in front of it would belong to no
/// statement and to no context (it was once silently lost), so a statement
/// that writes the word after another term is refused before any of its
/// terms is built.  OPEN (L2a): the decisions write the word first and say
/// nothing of a term before it; refusing is the conservative reading.
fn refuse_context_after_a_term(statement: &pest::iterators::Pair<Rule>) -> Result<(), Error<Rule>> {
    match statement
        .clone()
        .into_inner()
        .skip(1)
        .find(begins_with_context)
    {
        Some(term) => Err(Error::new_from_span(
            pest::error::ErrorVariant::CustomError {
                message: CONTEXT_BEGINS_ITS_LINE.to_string(),
            },
            crate::span::written(term.as_span()),
        )),
        None => Ok(()),
    }
}

/// A RELATIONSHIP WORD BESIDE `forced` IS REFUSED (`DECISIONS.md` §4b,
/// decided by the user on 2026-12-02): a drawn line states what its
/// `forced( … )` says, and there is one way to say it.  Before `forced` or
/// after it, the word is refused, offering the statement with the words in
/// the parentheses: `calls forced "x"` -> `forced(calls) "x"`, and `has`,
/// which cannot be drawn, left out.
///
/// OPEN (L4b): a word beside `forced(V)` is offered as `forced(V and W)`
/// (the line states both), and an `or` of words as their `and`: the one
/// spelling that keeps every word the user wrote that a line can state.
fn refuse_a_word_beside_forced(
    ctx: &ParserContext,
    line: &crate::relationship::DrawnLine,
    command: &crate::command::Command,
) -> Result<(), Error<Rule>> {
    let Some(word) = ctx.written_relationship() else {
        return Ok(());
    };
    let words = word.value().words();
    let has = words.iter().any(|w| w.is_has());
    let offered = crate::relationship::DrawnLine::of(
        line.words()
            .iter()
            .copied()
            .chain(words.iter().copied().filter(|w| !w.is_has())),
    )
    .expect("`has` is left out");
    let own: Vec<String> = command
        .own_terms()
        .filter(|term| !term.is_unit())
        .map(|term| term.span().as_str().trim().to_string())
        .collect();
    let offer = std::iter::once(offered.written())
        .chain(own)
        .collect::<Vec<_>>()
        .join(" ");
    let written = word.place().as_str().trim();
    let message = if has {
        format!(
            "`{written}` beside `forced`: containment cannot be drawn (it is the tree the \
             answer nests by, not a line a query adds), and a drawn line states what its \
             `forced( … )` says: write `{offer}`"
        )
    } else {
        format!(
            "`{written}` beside `forced`: a drawn line states what its `forced( … )` says, \
             and a relationship word says nothing more of it: write `{offer}`"
        )
    };
    Err(Error::new_from_span(
        pest::error::ErrorVariant::CustomError { message },
        word.place().as_pest_span(),
    ))
}

/// The refusal of a `context` word that does not begin its line.
pub(crate) const CONTEXT_BEGINS_ITS_LINE: &str = "`context` begins its line: write the words it \
     holds after it (`context project(\"kueue\") hide(package(\"fmt\"))`)";

/// ONE EXPRESSION PER KIND PER STATEMENT (`crate::verb::kind`).  Like every
/// other term, an expression acts on the statement it is written in, so its
/// place among the terms means nothing: `calls func` is `func calls`, and
/// two of one kind side by side are refused, with both ways to
/// join them.  This replaces the slot cascade inside one statement, where a
/// later term of a kind replaced an earlier one silently (`project("a")
/// project("b")` ran as the second), or both held as two terms that each
/// carried (`"main" not "len"`).  Asked once the statement's terms are all
/// read, and before its braces are, so that the message lists every term of
/// the kind and comes before anything about the braces.
fn refuse_two_of_a_kind(terms: &[WrittenTerm], places: &[pest::Span]) -> Result<(), Error<Rule>> {
    match two_of_a_kind(terms) {
        Some((at, message)) => Err(Error::new_from_span(
            pest::error::ErrorVariant::CustomError { message },
            places[at],
        )),
        None => Ok(()),
    }
}

/// A RELATIONSHIP WORD SAYS HOW ITS STATEMENT IS REACHED FROM ITS PARENT
/// (`DECISIONS.md` §1), and a top-level statement has no parent: a word
/// written on one is refused, and the message offers both directions in the
/// query's own terms.  With the statement's other terms `X` and the word `W`,
/// the two directions are `{ W X }` (what is reached from something by `W`)
/// and `X { W }` (what `X` reaches by `W`).  A statement with braces `P W {
/// C }` is the November form, where the word described the braces: the two
/// directions are then `P { W C }` and, when `C` is one statement with no
/// braces, `C { W P }`.
fn refuse_a_word_with_no_parent(
    ctx: &ParserContext,
    places: &[pest::Span],
    scope: Option<&pest::iterators::Pair<Rule>>,
) -> Result<(), Error<Rule>> {
    let Some(word) = ctx.written_relationship() else {
        return Ok(());
    };
    let place = word.place();
    let said = place.as_str().trim();
    let written = said;
    // The statement's terms, without the word, as written.
    let head = places
        .iter()
        .flat_map(|term| {
            let (start, end) = (term.start(), term.end());
            let text = term.get_input();
            if place.start() >= start && place.end() <= end {
                vec![
                    text[start..place.start()].to_string(),
                    text[place.end()..end].to_string(),
                ]
            } else {
                vec![text[start..end].to_string()]
            }
        })
        .flat_map(|part| {
            part.split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>()
        .join(" ");
    let with = |parts: &[&str]| {
        parts
            .iter()
            .filter(|part| !part.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let braced = |outer: &str, inner: &str| match outer {
        "" => format!("{{ {inner} }}"),
        outer => format!("{outer} {{ {inner} }}"),
    };
    let mut offers: Vec<String> = Vec::new();
    // The braces' statements, as written, after their `context` lines (they
    // stay in front: a `context` line takes no word), and whether they are
    // one statement with no braces of its own and no line beside it.
    let inner = scope.map(|scope| {
        let words = |pair: &pest::iterators::Pair<Rule>| {
            pair.as_str()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };
        let (lines, statements): (Vec<_>, Vec<_>) = scope
            .clone()
            .into_inner()
            .partition(|statement| is_context_line(statement));
        let lines: Vec<String> = lines
            .iter()
            .map(|line| format!("{};", words(line)))
            .collect();
        let text = if lines.is_empty() {
            let text = scope.as_str();
            text[1..text.len() - 1]
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            statements.iter().map(words).collect::<Vec<_>>().join("; ")
        };
        let one_plain = lines.is_empty()
            && statements.len() == 1
            && statements[0]
                .clone()
                .into_inner()
                .all(|part| part.as_rule() != Rule::scope);
        (lines.join(" "), text, one_plain)
    });
    match inner {
        Some((lines, inner, one_plain)) if !(lines.is_empty() && inner.is_empty()) => {
            offers.push(braced(&head, &with(&[&lines, written, &inner])));
            if one_plain {
                offers.push(braced(&inner, &with(&[written, &head])));
            }
        }
        _ => {
            offers.push(braced("", &with(&[written, &head])));
            if !head.is_empty() {
                offers.push(braced(&head, written));
            }
        }
    }
    let offers = offers
        .iter()
        .map(|offer| format!("`{offer}`"))
        .collect::<Vec<_>>()
        .join(" or ");
    Err(Error::new_from_span(
        pest::error::ErrorVariant::CustomError {
            message: format!(
                "`{said}` says how a statement is reached from its parent, and a top-level \
                 statement has none: write {offers}"
            ),
        },
        place.as_pest_span(),
    ))
}

/// Where a term stands to its statement's `where`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Placed {
    /// Before it, or in a statement with none.
    BeforeWhere,
    /// In the filter after it: the tests up to the first word that is none.
    Filter,
    /// After the filter ended.
    AfterFilter,
}

/// SOURCES (`crate::verb::source`, `DECISIONS.md` §1): a written source is
/// followed by `where` and its one filter; a test beside a source without
/// `where` is refused, and so are two sources side by side, a `where` with
/// no source or no test, a test outside the filter, a second filter, and
/// `union` meeting `where` without parentheses.  A filter that can never
/// hold of what the source is (`search("a") where func`) is refused with the
/// form that finds what holds one.  Asked once the statement's terms are all
/// read, as one expression per kind is.
fn refuse_what_sources_refuse(
    terms: &[WrittenTerm],
    places: &[pest::Span],
    placed: &[Placed],
    wheres: &[pest::Span],
) -> Result<(), Error<Rule>> {
    let refuse = |message: String, at: pest::Span| {
        Err(Error::new_from_span(
            pest::error::ErrorVariant::CustomError { message },
            at,
        ))
    };
    let sources: Vec<usize> = (0..terms.len())
        .filter(|&i| terms[i].source.is_some())
        .collect();
    // A statement's word as one side of a set word (`#x symbol union #y`),
    // said with the source terms beside it.
    for &i in &sources {
        let Some(word) = terms[i]
            .source
            .as_ref()
            .and_then(|s| s.operand_word.as_ref())
        else {
            continue;
        };
        let source_at = |j: Option<usize>| {
            j.and_then(|j| terms.get(j))
                .filter(|t| t.source.as_ref().is_some_and(|s| s.operand_word.is_none()))
                .map(|t| t.text.trim().to_string())
        };
        let before = source_at(i.checked_sub(1));
        let after = source_at(Some(i + 1));
        let (from, to) = word.place;
        let at = pest::Span::new(places[i].get_input(), from, to).unwrap_or(places[i]);
        return refuse(word.refusal(before.as_deref(), after.as_deref()), at);
    }
    if sources.len() > 1 {
        let quoted: Vec<String> = sources
            .iter()
            .map(|&i| format!("`{}`", terms[i].text))
            .collect();
        let listed = match quoted.split_last() {
            Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
            None => unreachable!("two sources"),
        };
        let union = sources
            .iter()
            .map(|&i| terms[i].text.as_str())
            .collect::<Vec<_>>()
            .join(" union ");
        return refuse(
            format!("two sources side by side, {listed}: join them with `union`: `{union}`"),
            places[sources[1]],
        );
    }
    let Some(&at) = sources.first() else {
        return match wheres.first() {
            Some(place) => refuse(where_needs_a_source(), *place),
            None => Ok(()),
        };
    };
    let source = terms[at].source.as_ref().expect("a source term");
    let tests: Vec<usize> = (0..terms.len()).filter(|&i| terms[i].is_test()).collect();
    let filter: Vec<usize> = tests
        .iter()
        .copied()
        .filter(|&i| placed[i] == Placed::Filter)
        .collect();
    // Every test of the statement, in the order written: the one filter
    // the refusals offer.
    let all_tests: Vec<String> = source
        .filter
        .iter()
        .flatten()
        .cloned()
        .chain(tests.iter().map(|&i| terms[i].text.clone()))
        .collect();
    let joined = all_tests.join(" ");
    let written_source = if source.bare.is_some() {
        format!("({})", source.text)
    } else {
        source.text.clone()
    };
    // What can never hold of what the source is.
    let never = |tests: &[usize]| -> Option<String> {
        let rows = source.rows_always.clone()?;
        let mut parts = vec![rows];
        for &i in tests {
            parts.push(terms[i].predicate.clone()?);
        }
        never_matches(&CompositeFilter::and(parts))?;
        let said = tests
            .iter()
            .map(|&i| terms[i].text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        Some(format!(
            "a match of `{}` is never `{said}`: for the `{said}` holding one, write `{said} {{ \
             has {} }}`",
            source.text, source.text
        ))
    };
    if source.filter.is_some() && (!wheres.is_empty() || !tests.is_empty()) {
        let at = wheres.first().copied().unwrap_or(places[tests[0]]);
        return refuse(
            format!(
                "one `where` per statement: write `{} where {joined}`",
                source.text
            ),
            at,
        );
    }
    let Some(&first_where) = wheres.first() else {
        if let Some(&first) = tests.first() {
            if let Some(message) = never(&tests) {
                return refuse(message, places[first]);
            }
            return refuse(
                format!(
                    "a test beside a source takes `where`: write `{written_source} where {joined}`"
                ),
                places[first],
            );
        }
        return Ok(());
    };
    if let Some(word) = source.bare {
        let filter_terms: Vec<WrittenTerm> = filter.iter().map(|&i| terms[i].clone()).collect();
        return refuse(
            set_meets_where(word, &source.text, &filter_terms),
            first_where,
        );
    }
    if let Some(&outside) = tests.iter().find(|&&i| placed[i] != Placed::Filter) {
        return refuse(
            format!(
                "one `where` per statement: write `{} where {joined}`",
                source.text
            ),
            places[outside],
        );
    }
    if let Some(&second) = wheres.get(1) {
        return refuse(
            format!(
                "one `where` per statement: write `{} where {joined}`",
                source.text
            ),
            second,
        );
    }
    if filter.is_empty() {
        return refuse(where_takes_tests(&source.text), first_where);
    }
    if let Some(message) = never(&filter) {
        return refuse(message, places[filter[0]]);
    }
    Ok(())
}

pub fn build_empty_statement(ctx: Rc<ParserContext>, span: Span) -> Rc<Statement> {
    let scope: Rc<dyn Scope> = Rc::new(EmptyScope::new());
    let sub_ctx = ParserContext::derive(ctx.clone(), span.clone());
    // The empty braces' one statement relates to their owner as the owner
    // said (`{ has }` is containment), in the record of its block.
    let (command, context) = sub_ctx.command(span);
    let statement = Statement::new(command, context, scope.clone());
    scope.set_parent(Rc::downgrade(&statement));
    return statement;
}

pub fn build_dependency_graph(
    statement: Rc<Statement>,
    labeled_statements_map: &LabeledStatements,
    tree_of: &HashMap<*const Statement, usize>,
) -> Result<(), pest::error::Error<Rule>> {
    let mut state = statement.get_state_mut();
    if let Some(parent) = statement.parent().and_then(|p| p.upgrade()) {
        // Add a parent as a dependent
        state.dependents.push(StatementDependent::new(
            parent.clone(),
            DependencyRole::Parent,
        ));
    }

    for child in statement.children() {
        state.dependents.push(StatementDependent::new(
            child.clone(),
            DependencyRole::Child,
        ));

        // Add ourself as a dependency to the child
        child
            .get_state_mut()
            .dependencies
            .push(StatementDependency::new(
                statement.clone(),
                DependencyRole::Child,
            ));
    }

    // For every user verb, add current statement as dependent to the labeled statements
    for user in statement.command().selectors() {
        let Some(label) = user.get_label() else {
            continue;
        };
        let labeled_statements =
            if let Some(labeled_statements) = labeled_statements_map.get_statements(&label) {
                labeled_statements
            } else {
                return Err(label_not_defined(&label, user.span()));
            };

        refuse_out_of_order(&statement, labeled_statements, &label, tree_of, user.span())?;

        for labeled_statement in labeled_statements {
            labeled_statement
                .get_state_mut()
                .dependents
                .push(StatementDependent::new_user(
                    statement.clone(),
                    label.as_str(),
                ));

            // Add ourself as a dependency to the labeled statement
            state.dependencies.push(StatementDependency::new(
                labeled_statement.clone(),
                DependencyRole::User,
            ));
        }
    }

    // Labels referenced from inside layer-creating verbs
    // (e.g. `ephemeral_instance(symbol="@foo", …)` inside `layer { … }`).
    // The verb itself isn't a user-selector — its label reference is
    // buried inside its arguments — so it doesn't get picked up by the
    // selector iteration above.  Surface them as `PreSeedLabel` edges
    // so (a) the label name travels with the edge and `run_trees`
    // can resolve it from the dependency's completed selection without
    // needing the `labeled_statements` map at execution time, and
    // (b) the budget gate in `stage_read` sees that the labelled
    // statement's selection is consumed.
    //
    // We use `PreSeedLabel`, not `User`: a layer-using statement's
    // selection is determined once the layer materialises, and a `User`
    // edge would make it a label use, given its label's rows
    // (`given::give_lone`).  `PreSeedLabel` is the right semantic name for "bring this label's IDs from an earlier tree."
    for (label, literal) in statement.command().layer_label_refs() {
        let labeled_statements =
            if let Some(labeled_statements) = labeled_statements_map.get_statements(&label) {
                labeled_statements
            } else {
                return Err(label_not_defined(&label, literal.as_pest_span()));
            };

        // The one label order (`refuse_out_of_order`): a layer's `@label`
        // is used as every label is.  Its refusals stand at the literal that
        // uses the label: the words they are about.
        refuse_out_of_order(
            &statement,
            labeled_statements,
            &label,
            tree_of,
            literal.as_pest_span(),
        )?;

        let label_rc: Rc<str> = Rc::from(label.as_str());
        for labeled_statement in labeled_statements {
            // Dedupe: same (statement, label) pair shouldn't get
            // duplicate PreSeedLabel edges if two ephemeral verbs in
            // the same statement reference the same `@label`.
            let already_dep = state.dependencies.iter().any(|d| {
                matches!(
                    &d.dependency_role,
                    DependencyRole::PreSeedLabel(l) if l.as_ref() == label.as_str()
                ) && Rc::ptr_eq(&d.dependency, labeled_statement)
            });
            if already_dep {
                continue;
            }
            let role = DependencyRole::PreSeedLabel(label_rc.clone());
            labeled_statement
                .get_state_mut()
                .dependents
                .push(StatementDependent::new(statement.clone(), role.clone()));
            state
                .dependencies
                .push(StatementDependency::new(labeled_statement.clone(), role));
        }
    }

    Ok(())
}

/// THE REFUSAL OF A LABEL USED AND NOT DEFINED, the one sentence for `#l`,
/// `use("l")` and a `@l` in a `layer { }` block, at `span`.
fn label_not_defined(label: &str, span: pest::Span<'_>) -> pest::error::Error<Rule> {
    Error::new_from_span(
        pest::error::ErrorVariant::CustomError {
            message: format!(
                "label `{label}` is not defined: define it with `@{label}` on an earlier \
                 statement, separated by `;`"
            ),
        },
        span,
    )
}

/// THE LABEL ORDER (roadmap unit L3; `1-semantics.md` law 12): a label is
/// used only by the top-level statements after the one that defines it.
/// `;` is the only order, so a statement in braces is as late as its
/// top-level statement, and `tree_of` maps every statement to the position
/// of its top-level statement.
///
/// Two refusals, decided here, before anything runs:
///
/// - a label that a later statement defines;
/// - a label that the same top-level statement defines.  The user,
///   2026-12-02 (`DECISIONS.md` §4a): refused as "not executable yet" -- it
///   is no rule of the language, and the compiled core may run it.
///
/// When a label is defined more than once, every definition must come
/// first; the first one that does not is named.
///
/// OPEN (L3): "inside the statement that defines it" is read as inside the
/// same TOP-LEVEL statement -- a sibling's or a child's use of a label is
/// refused as "not executable yet" just as the user's example is -- and a
/// `@label` inside a `layer { }` block gets the same two refusals as `#x`
/// (it had its own wording, "split with `;`").
fn refuse_out_of_order(
    statement: &Rc<Statement>,
    definitions: &[Rc<Statement>],
    label: &str,
    tree_of: &HashMap<*const Statement, usize>,
    span: pest::Span<'_>,
) -> Result<(), pest::error::Error<Rule>> {
    let Some(&used_in) = tree_of.get(&Rc::as_ptr(statement)) else {
        return Ok(());
    };
    for definition in definitions {
        let Some(&defined_in) = tree_of.get(&Rc::as_ptr(definition)) else {
            continue;
        };
        let message = if defined_in == used_in {
            format!(
                "label `{label}` is defined in this same statement: a label used inside the \
                 statement that defines it is not executable yet; define it in an earlier \
                 statement, separated by `;`"
            )
        } else if defined_in > used_in {
            format!(
                "label `{label}` is defined by a later statement: a label is used only by \
                 the statements after the one that defines it; move that statement before \
                 this one, separated by `;`"
            )
        } else {
            continue;
        };
        return Err(Error::new_from_span(
            pest::error::ErrorVariant::CustomError { message },
            span,
        ));
    }
    Ok(())
}
