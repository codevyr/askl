//! WHAT `no` DID NOT TEST, SAID (unit NO3; `DECISIONS.md` §4j, "The texts of
//! what `no` did not test", chosen by the owner on 2026-12-24).
//!
//! A `no` statement keeps its parent's row when no line its word admits runs
//! from the row to what the `no` statement ended with.  What the test could
//! not see is said of the PARENT's answer, at the `no` statement's words.
//! ONE MECHANISM: what the `no` line met at its parent end and why each
//! parent was kept or left out.  The left-out side is counted by the
//! parent's own read, one count per reason ([`index::db_diesel::Tested`],
//! [`crate::statement::compiled::NoCounts`]): nothing is read for it here.
//! The kept side ("kept although") is read here, from the KEPT rows only (at
//! most [`not_asked::NOT_ASKED_NEIGHBOUR_ROWS`] of them, "at least" past
//! that), with the request's one budget of notice reads
//! ([`not_asked::NOT_ASKED_READS`]).  The sentences, `P` the parent as
//! messages name it, `N` the `no` statement as written:
//!
//! 1. A name under `no` that matches nothing: "`"kfreee"` matched no
//!    symbols, so `no "kfreee"` kept every `func(g"vfs_*")`" -- said in
//!    place of the bare "matched no symbols" of a statement in `N`'s subtree
//!    ([`matched_nothing`]), when the line left no parent out; where it left
//!    some out (what it reaches has no body: unknown, never a yes) the bare
//!    sentence stands.
//! 2. Left out for what could not be asked: "3 symbols in `P` are left out:
//!    each relates to a `func` that is only declared in this index, so `{
//!    "malloc" }` could not be asked of it."
//! 3. Left out for an unstated role (choice 4): "2 symbols in `P` are left
//!    out: each refers to `"kfree"` without stating a role, so `no calls`
//!    could not be decided for it. `no refs "kfree"` asks for no reference
//!    at all."
//! 4. Kept although hidden (choice 6), only when hiding changed which
//!    parents are kept: "4 symbols in `P` are kept although they relate to
//!    what `hide("printk")` (line 1) hides: `N` did not test it. Write
//!    `unhide` on it (`N unhide`) to test everything."
//! 5. Kept although folded (choice 11), for an `N` that names nothing, only
//!    when folding changed which parents are kept: "4 symbols in `P` are
//!    kept although they relate to folded (macro-generated) symbols: `N` did
//!    not test them. Add `unnest` to test them (`unnest N`), or name one."
//! 6. An empty answer: "every `P` relates to `"kfree"`, so `no "kfree"`
//!    keeps none", only when `P` ended empty, some row of it passed its other
//!    tests (`compiled::Spared`: the core read again without the `no` line
//!    has a match), and every parent was left out for a known line (none
//!    undecided, none for an unstated role, none for what could not be
//!    asked).  Where `P` has another line to a child (a start, `some`, the
//!    child it was found from): "every `P` that passes its other tests
//!    relates to `"kfree"`, so `no "kfree"` keeps none" (the chair's reading,
//!    2026-12-24).  Where no row passed them, the notes of those lines stand
//!    and 6 is not said; where one did, those notes are not said (they would
//!    be false: rows related before the `no` line).
//! 7. The chair's readings: a parent only declared gets BN's sentences,
//!    quoting the braces (`not_asked`, and C here when the `no` line was the
//!    only one); a container kept although it holds a file the index did not
//!    read (choice 13): "3 symbols in `P` are kept although they hold files
//!    the index did not read: `N` did not test those files."
//!
//! NEVER A WRONG SENTENCE.  "Kept although" (4, 5) is said only of an `N`
//! whose braces hold no statement: what its braces would ask of a hidden or
//! folded symbol is not read, so whether it changed the answer is not
//! known.  6 is said only where `N`'s subtree is one level deep: deeper, a
//! survivor of `N` may stand on what could not be asked below it.  A read
//! that would pass its bound, or the request's budget, says "at least" or
//! nothing.  No notice for a call through a slot or a macro under `no`
//! (the owner, 12-22: "just not called directly").

use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use index::db_diesel::{
    AskSide, BySymbol, CompositeFilter, Drivers, NodePredicate, Operand, Set, Traversal,
    TraversalMode, Way, SYMBOL_TYPE_DIRECTORY, SYMBOL_TYPE_MODULE,
};
use index::edge::{Edge, RefTest};
use index::symbols::SymbolInstanceId;

use super::hiding::{self, Depth};
use super::not_asked::{self, NOT_ASKED_NEIGHBOUR_ROWS};
use super::{answered_nothing, names_nothing, related, role_words, spoken_of, Asked};
use crate::cfg::ControlFlowGraph;
use crate::diagnostic::{counted, Diagnostic, DiagnosticKind};
use crate::execution_context::{statement_key, ExecutionContext};
use crate::hierarchy::Hierarchy;
use crate::statement::compiled::{NoCounts, Spared};
use crate::statement::hidden::compile;
use crate::statement::{ChildKind, Statement, StatementPredicate};
use crate::verb::VerbClass;

/// Every `no` statement whose parent a notice may speak of, with that
/// parent.
fn no_lines(statements: &[Rc<Statement>]) -> Vec<(Rc<Statement>, Rc<Statement>)> {
    statements
        .iter()
        .filter(|s| matches!(s.kind(), ChildKind::No))
        .filter_map(|no| {
            let parent = no.parent().and_then(|p| p.upgrade())?;
            spoken_of(&parent).then(|| (parent, no.clone()))
        })
        .collect()
}

/// The `no` statement as written, on one line: `no "kfree"`, `no func {
/// "kfree" }`.
fn as_written(no: &Statement) -> String {
    Diagnostic::quote(no.command().span().as_str())
}

/// Query text that runs where it is offered: not cut by [`Diagnostic::quote`].
fn runs(text: String) -> Option<String> {
    (!text.ends_with('…')).then_some(text)
}

/// What a `no` statement's words ask for, without `no`, its mode, its
/// relationship word and its hiding: `func` of `no calls func hide("x")`.
fn tested_words(no: &Statement) -> Option<String> {
    let command = no.command();
    let whole = command.span();
    let (mut start, mut end) = (usize::MAX, 0usize);
    for term in command.own_terms() {
        if term.is_unit() || matches!(term.class(), VerbClass::Relationship | VerbClass::Hiding) {
            continue;
        }
        let span = term.span();
        if matches!(span.as_str().trim(), "no" | "some") {
            continue;
        }
        start = start.min(span.start());
        end = end.max(span.end());
    }
    (start < end).then(|| Diagnostic::quote(whole.sub_span(start, end).as_str()))
}

/// What a `no` statement tests, without `no` and its relationship word:
/// its words, and its braces when they hold statements (`func { "kfree" }`).
fn tested(no: &Statement) -> Option<String> {
    let words = tested_words(no)?;
    if no.children().any(|c| !c.is_context_line()) {
        Some(format!("{words} {}", not_asked::braces(no)))
    } else {
        Some(words)
    }
}

/// Whether a `no` statement's braces hold a statement.
fn has_braces(no: &Statement) -> bool {
    no.children().any(|c| !c.is_context_line())
}

/// Whether a statement of the `no` subtree below its own braces has braces
/// of its own: a survivor of the `no` statement may then stand on what
/// could not be asked further down.
fn deep(no: &Statement) -> bool {
    no.children()
        .filter(|c| !c.is_context_line())
        .any(|c| c.children().any(|g| !g.is_context_line()))
}

/// "N symbols in `P` are …" / "1 symbol in `P` is …".
fn symbols_in(count: u64, at_least: bool, parent: &Statement) -> (String, bool) {
    let count = count as usize;
    let one = count == 1 && !at_least;
    (
        format!(
            "{} in `{}` {}",
            counted(count, at_least, "symbol", "symbols"),
            parent.command().name(),
            if one { "is" } else { "are" }
        ),
        one,
    )
}

/// Whether the parent's answer is a lower bound.
fn cut(parent: &Rc<Statement>, ctx: &ExecutionContext) -> bool {
    parent.get_selection(ctx).is_some_and(|s| s.cut())
}

/// SENTENCE 1: what a statement under `no` that matched nothing says, in
/// place of its own "matched no symbols", which a notice does not say of a
/// statement under `no` ([`spoken_of`]).  Said at the statement's words, as
/// the bare sentence is, so that the spellings that find something are
/// offered for it as for any other.
pub(crate) fn matched_nothing(
    statements: &[Rc<Statement>],
    ctx: &ExecutionContext,
) -> Vec<Diagnostic> {
    let mut said = Vec::new();
    for (parent, no) in no_lines(statements) {
        let counts = ctx
            .compiled
            .tested
            .get(&(statement_key(&parent), statement_key(&no)));
        // Nothing left out: every asked parent was kept (and one was asked:
        // of a parent none of whose rows has a body nothing was kept).
        let kept_every = counts.is_some_and(|c| c.asked > 0 && c.asked == c.kept);
        let mut subtree = vec![no.clone()];
        let mut at = 0;
        while at < subtree.len() {
            let children: Vec<Rc<Statement>> = subtree[at].children().collect();
            subtree.extend(children);
            at += 1;
        }
        for statement in &subtree {
            for warning in statement
                .get_state()
                .warnings
                .iter()
                .filter(|w| w.kind == DiagnosticKind::NoMatch)
            {
                let mut warning = warning.clone();
                if kept_every {
                    warning.message = format!(
                        "{}, so `{}` kept every `{}`",
                        warning.message,
                        as_written(&no),
                        parent.command().name()
                    );
                }
                said.push(warning);
            }
        }
    }
    said
}

/// What [`said`] says, and the statements whose empty answer it explains
/// (by identity): an optional statement among them is not also said to
/// have found nothing.
pub(super) struct NotTested {
    pub said: Vec<Diagnostic>,
    pub explained: HashSet<usize>,
}

/// SENTENCES 2 TO 7 (the module doc), in the order the query writes the
/// `no` statements.
pub(super) async fn said(
    statements: &[Rc<Statement>],
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> NotTested {
    let mut out = NotTested {
        said: Vec::new(),
        explained: HashSet::new(),
    };
    let mut messages: HashSet<String> = HashSet::new();
    let already: HashSet<String> = statements
        .iter()
        .flat_map(|s| s.get_state().warnings.clone())
        .map(|w| w.message)
        .collect();
    for (parent, no) in no_lines(statements) {
        let at = no.command().place().clone();
        let mut say = |message: String, out: &mut NotTested| {
            if !already.contains(&message) && messages.insert(message.clone()) {
                out.said.push(Diagnostic::passed_over(at.clone(), message));
            }
        };
        let counts = ctx
            .compiled
            .tested
            .get(&(statement_key(&parent), statement_key(&no)))
            .copied();
        let empty = answered_nothing(&parent, ctx);
        if let Some(counts) = counts {
            let spared = ctx
                .compiled
                .spared
                .get(&(statement_key(&parent), statement_key(&no)))
                .copied();
            for message in left_out(&parent, &no, &counts, spared, cut(&parent, ctx), empty) {
                say(message, &mut out);
            }
        }
        // A parent nothing was asked of: BN's sentence of a statement only
        // declared, quoting its braces, where no other line's note did.
        if empty && counts.is_none_or(|c| c.asked == 0) {
            let issuer = index::db_diesel::sql_trace::Issuer {
                statement: Some(statement_key(&parent)),
                step: index::db_diesel::sql_trace::Step::Notices,
            };
            match index::db_diesel::sql_trace::issued_for(
                issuer,
                not_asked::only_declared(&parent, ctx, cfg),
            )
            .await
            {
                Ok(Some(declared)) => {
                    out.explained.insert(statement_key(&parent));
                    say(declared.message, &mut out);
                }
                Ok(None) => {}
                Err(e) => tracing::debug!("whether a statement is only declared: {}", e),
            }
        }
        if !empty {
            match kept_although(&parent, &no, ctx, cfg).await {
                Ok(sentences) => {
                    for message in sentences {
                        say(message, &mut out);
                    }
                }
                Err(e) => tracing::debug!("what `no` kept although: {}", e),
            }
        }
    }
    out
}

/// Sentences 2, 3 and 6, from the counts of the parent's read.
fn left_out(
    parent: &Rc<Statement>,
    no: &Rc<Statement>,
    counts: &NoCounts,
    spared: Option<Spared>,
    at_least: bool,
    empty: bool,
) -> Vec<String> {
    let mut said = Vec::new();
    // 2: what it relates to could not be asked.
    // Said of braces only: a `no` statement without braces asks nothing of
    // its rows (a label use, a set expression: what they hold is a value,
    // unit ST2), so nothing it reaches is left out as unknown.
    if counts.by_unknown > 0 && has_braces(no) {
        if let Some(words) = tested_words(no) {
            let (subject, one) = symbols_in(counts.by_unknown, at_least, parent);
            said.push(format!(
                "{subject} left out: {} relates to a `{words}` that is only declared in this \
                 index, so `{}` could not be asked of it.",
                if one { "it" } else { "each" },
                not_asked::braces(no),
            ));
        }
    }
    // 3: a reference that states no role (choice 4).
    if counts.by_unstated_role > 0 {
        // Its general shape where the `no` statement names nothing: a
        // parent left out for what is not known is always said.
        let target =
            tested(no).map_or_else(|| "a symbol".to_string(), |target| format!("`{target}`"));
        {
            let (subject, one) = symbols_in(counts.by_unstated_role, at_least, parent);
            let asked = no.relationship();
            // A line decided on the pair (unit PA2) could not decide its
            // whole expression; a word, its role words.
            let words = match super::pair_expression(no) {
                Some(_) => asked.written().unwrap_or_default(),
                None => role_words(asked).roles,
            };
            let mut sentence = format!(
                "{subject} left out: {} refers to {target} without stating a role, so `no {}` \
                 could not be decided for it.",
                if one { "it" } else { "each" },
                words,
            );
            if let Some(offer) = with_refs(no) {
                sentence.push_str(&format!(" `{offer}` asks for no reference at all."));
            }
            said.push(sentence);
        }
    }
    // 6: every parent that passed its other tests had the line.  Whether a
    // row passed them is the empty core's ([`Spared`]); without it, the
    // counts' (a parent with no other line: a row asked, none kept).
    let known = counts.by_budget == 0
        && counts.by_unstated_role == 0
        && counts.by_unknown == 0
        && !deep(no);
    let passed = match spared {
        Some(spared) => spared.passed,
        None => counts.asked > 0 && counts.kept == 0,
    };
    if empty && !at_least && known && passed {
        if let Some(target) = tested(no) {
            let others = if spared.is_some_and(|s| s.others) {
                " that passes its other tests"
            } else {
                ""
            };
            said.push(format!(
                "every `{}`{others} relates to `{target}`, so `{}` keeps none",
                parent.command().name(),
                as_written(no)
            ));
        }
    }
    said
}

/// The `no` statement with `refs` in place of its role words, as query text
/// (`no refs "kfree"`); a relation word beside them stays (`no refs or
/// holds "x"`).  `None` where the words cannot be told apart.
fn with_refs(no: &Statement) -> Option<String> {
    let text = as_written(no);
    let expression = no.relationship().written()?;
    let relations: Vec<String> = no
        .relationship()
        .words()
        .iter()
        .filter(|word| word.relation().is_some())
        .map(|word| word.text().to_string())
        .collect();
    let at = text.find(&expression)?;
    // The expression stands among the words in front, outside any quotes.
    if text[..at].matches('"').count() % 2 != 0 {
        return None;
    }
    let refs = std::iter::once("refs".to_string())
        .chain(relations)
        .collect::<Vec<_>>()
        .join(" or ");
    runs(format!(
        "{}{refs}{}",
        &text[..at],
        &text[at + expression.len()..]
    ))
}

/// The rows the parent kept, at most [`NOT_ASKED_NEIGHBOUR_ROWS`] of them,
/// with each one's symbol, and whether there were more (or the answer is a
/// lower bound): what "kept although" is read from.
fn kept_rows(
    parent: &Rc<Statement>,
    ctx: &ExecutionContext,
) -> Option<(Vec<SymbolInstanceId>, HashMap<SymbolInstanceId, i64>, bool)> {
    let selection = parent.get_selection(ctx)?;
    let mut symbols = HashMap::new();
    for node in &selection.nodes {
        symbols.insert(node.instance_id(), i64::from(node.symbol.id));
    }
    let mut ids: Vec<SymbolInstanceId> = symbols.keys().copied().collect();
    ids.sort();
    let more = ids.len() > NOT_ASKED_NEIGHBOUR_ROWS || selection.cut();
    ids.truncate(NOT_ASKED_NEIGHBOUR_ROWS);
    (!ids.is_empty()).then_some((ids, symbols, more))
}

/// The `no` line's edge as its read tests it: a role word admits the
/// references that state no role as well (choice 4: unknown counts).
fn tested_edge(no: &Statement) -> Edge {
    let edge = no.edge_expr().row_test();
    let refs = edge.refs().map(|test| {
        if test.roles().bits() == 0 {
            test
        } else {
            test.or(RefTest::UNSTATED)
        }
    });
    Edge::of(edge.has(), refs).unwrap_or(edge)
}

/// The symbols of `kept` that relate along `no`'s line to one of `rows`.
async fn relating(
    kept: &[SymbolInstanceId],
    symbols: &HashMap<SymbolInstanceId, i64>,
    rows: &Operand<SymbolInstanceId>,
    parent: &Statement,
    no: &Statement,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<(usize, bool)>> {
    let found = super::bound(rows);
    if found.is_empty() {
        return Ok(Some((0, false)));
    }
    if !not_asked::spend(ctx) {
        return Ok(None);
    }
    let related = cfg
        .index
        .which_relate_inside_parents(
            &Operand::Whole(Set::as_given(kept.to_vec())),
            rows,
            AskSide::Parents,
            BySymbol {
                parents: parent.stands_for_symbols(),
                children: no.stands_for_symbols(),
            },
            tested_edge(no),
            Way::SelectsParent,
            &not_asked::bounded(ctx),
        )
        .await?;
    let symbols: BTreeSet<i64> = related
        .ids
        .iter()
        .filter_map(|id| symbols.get(id))
        .copied()
        .collect();
    Ok(Some((symbols.len(), !related.whole || rows.is_cut())))
}

/// Sentences 4, 5 and the container sentence of 7: what the parent kept
/// although the `no` statement left it out of the test.
async fn kept_although(
    parent: &Rc<Statement>,
    no: &Rc<Statement>,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Vec<String>> {
    let mut said = Vec::new();
    let Some((kept, symbols, more)) = kept_rows(parent, ctx) else {
        return Ok(said);
    };
    let kept_rows = Operand::Whole(Set::as_given(kept.clone()));
    let drivers = Drivers::Given {
        by_symbol: parent.stands_for_symbols(),
    };
    let eph = not_asked::bounded(ctx);
    let written = as_written(no);
    let they = |one: bool| if one { "it" } else { "they" };
    let relate = |one: bool| if one { "relates" } else { "relate" };
    let hold = |one: bool| if one { "holds" } else { "hold" };

    // 4: what the query hides, for a `no` statement that tests no braces.
    let words = hiding::written(no);
    let hides: Vec<&hiding::Written> = words.iter().filter(|w| w.is_hide()).collect();
    if !hides.is_empty() && !has_braces(no) {
        let shown = compile(words.iter().map(|w| w.hiding.clone()).collect());
        let own = StatementPredicate::of(no.command(), Vec::new());
        if let (false, Some(own)) = (shown.is_empty(), own.for_notice().cloned()) {
            if not_asked::spend(ctx) {
                let hidden = related(
                    Asked::Child,
                    no,
                    &kept_rows,
                    tested_edge(no),
                    vec![
                        own.filter().clone(),
                        CompositeFilter::not(CompositeFilter::and(shown)),
                    ],
                    drivers,
                    &eph,
                    cfg,
                )
                .await?;
                if let Some((count, cut)) =
                    relating(&kept, &symbols, &hidden, parent, no, ctx, cfg).await?
                {
                    if count > 0 {
                        let (subject, one) = symbols_in(count as u64, more || cut, parent);
                        let who =
                            hiding::listed(&hides.iter().map(|w| w.cited()).collect::<Vec<_>>());
                        let mut sentence = format!(
                            "{subject} kept although {} {} to what {who} {}: `{written}` did not \
                             test it.",
                            they(one),
                            relate(one),
                            if hides.len() == 1 { "hides" } else { "hide" },
                        );
                        // As notice 7: what the statement's own word hides
                        // is hidden on purpose, and `unhide` is not offered.
                        if hides.iter().any(|w| w.depth != Depth::Own) {
                            if let Some(offer) = runs(format!("{written} unhide")) {
                                sentence.push_str(&format!(
                                    " Write `unhide` on it (`{offer}`) to test everything."
                                ));
                            }
                        }
                        said.push(sentence);
                    }
                }
            }
        }
    }

    // 5: folded symbols, for a `no` statement that names nothing.
    if names_nothing(no)
        && no.listing_mode() == TraversalMode::Unfolded
        && !has_braces(no)
        && not_asked::spend(ctx)
    {
        if let Some(own) = super::predicate(no) {
            let folded = cfg
                .index
                .find_child_instance_ids(
                    &kept_rows,
                    tested_edge(no),
                    &Traversal::default().folded_only().into(),
                    &NodePredicate::and(vec![own.filter().clone()]),
                    super::super::optional::child_keeps(no),
                    drivers,
                    None,
                    &eph,
                )
                .await?
                .ids;
            if let Some((count, cut)) =
                relating(&kept, &symbols, &folded, parent, no, ctx, cfg).await?
            {
                if count > 0 {
                    let (subject, one) = symbols_in(count as u64, more || cut, parent);
                    let mut sentence = format!(
                        "{subject} kept although {} {} to folded (macro-generated) symbols: \
                         `{written}` did not test them.",
                        they(one),
                        relate(one),
                    );
                    match runs(format!("unnest {written}")) {
                        Some(offer) => sentence.push_str(&format!(
                            " Add `unnest` to test them (`{offer}`), or name one."
                        )),
                        None => sentence.push_str(" Add `unnest` to test them, or name one."),
                    }
                    said.push(sentence);
                }
            }
        }
    }

    // 7 (choice 13): a container kept although it holds a file nothing read.
    let container = super::predicate(parent).is_some_and(|own| {
        crate::verb::only_of_types(own.filter(), &[SYMBOL_TYPE_DIRECTORY, SYMBOL_TYPE_MODULE])
    });
    if container && not_asked::spend(ctx) {
        let unread: BTreeSet<i64> = cfg
            .index
            .over_unread_files(&kept, &ctx.eph)
            .await?
            .iter()
            .filter_map(|id| symbols.get(id))
            .copied()
            .collect();
        if !unread.is_empty() {
            let (subject, one) = symbols_in(unread.len() as u64, more, parent);
            said.push(format!(
                "{subject} kept although {} {} files the index did not read: `{written}` did not \
                 test those files.",
                they(one),
                hold(one),
            ));
        }
    }
    Ok(said)
}
