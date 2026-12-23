//! THE TOP-LEVEL REFUSAL (decision 7; roadmap unit L4): **a top-level
//! statement, with its children, must start from something definite
//! somewhere** -- a name, a glob or a source ([`super::role`]).  One that
//! starts from nothing definite cannot produce anything (no statement in it
//! drives a read: each would be derived from a neighbour), so it is refused
//! before anything runs, and the refusal offers the two forms that start from
//! every match: `all where` with `some` in front of the statements of its
//! braces (each kept only if its braces find something), and `all where`
//! alone (each, with what its braces find).
//!
//! `some` makes a statement required; it starts nothing, so `func { some
//! data }` is refused too.  A drawn statement (`forced`) is selected by
//! itself, as a top-level statement is, and is held to the same rule.  A
//! label use is a source: it starts from its label's rows, so a statement
//! that uses one is never refused here.  A `context` line is no statement.
//!
//! OPEN (L4): structure alone is refused too -- `{ }`, `{{}}`, a
//! statement of only `limits(…)` or `hide(…)` -- because it starts from
//! nothing definite (until L4 such a statement answered nothing, silently,
//! as "harmless degenerate structure").  The design text states the rule
//! for every top-level statement and makes no exception.

use super::{ChildKind, Selects, Statement};
use crate::hierarchy::Hierarchy;
use crate::parser::Rule;
use pest::error::{Error, ErrorVariant};

/// Whether `statement` or a statement in its braces names a start.  A drawn
/// statement in the braces is a tree of its own ([`super::drawn`]) and is
/// not counted; nor is a `no` child, which starts nothing for its parent
/// (`DECISIONS.md` §4j choice 5): a statement whose only children are `no`
/// children starts from what its own words give.
pub(super) fn tree_names_a_start(statement: &Statement) -> bool {
    statement.names_a_start()
        || statement
            .children()
            .filter(|c| !matches!(c.kind(), ChildKind::No))
            .any(|c| tree_names_a_start(&c))
}

/// Where the offered forms change what the user wrote, by position in the
/// query's text.
pub(super) struct Written {
    /// The statement as written: its start and end in the query.
    pub(super) span: (usize, usize),
    /// Where `all where` goes: in front of the first test the statement
    /// wrote; `None` when it wrote no test.
    pub(super) first_test: Option<usize>,
    /// Where `all` goes when the statement wrote no test: its start, after a
    /// `quiet` in front.
    pub(super) start: usize,
    /// Where `some ` goes in its braces: in front of each statement that
    /// does not already say `some` (or `forced`), or into braces that hold
    /// no statement.
    pub(super) some_at: Vec<usize>,
    /// The braces already say `some` in front of a statement.
    pub(super) says_some: bool,
    /// Words of the statement to leave out of every offer, each with the
    /// space after it: `some` written on a top-level statement.
    pub(super) drops: Vec<(usize, usize)>,
}

impl Written {
    /// The statement's text with `edits` (position, length removed, text
    /// inserted) applied.
    fn edited(&self, source: &str, mut edits: Vec<(usize, usize, String)>) -> String {
        let (start, end) = self.span;
        edits.extend(self.drops.iter().map(|&(at, len)| (at, len, String::new())));
        // From the end, so that every position still holds; at one position
        // a word is left out before text is put in front of what follows.
        edits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
        let mut text = source[start..end].to_string();
        for (at, len, insert) in edits {
            let at = at - start;
            text.replace_range(at..at + len, &insert);
        }
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// The statement started from every match: `all where` in front of its
    /// tests (or `all` when it wrote none), and `some ` in front of the
    /// statements of its braces when `with_some`.
    fn from_all(&self, source: &str, with_some: bool) -> String {
        let mut edits = vec![match self.first_test {
            Some(at) => (at, 0, "all where ".to_string()),
            None => (self.start, 0, "all ".to_string()),
        }];
        if with_some {
            edits.extend(self.some_at.iter().map(|&at| (at, 0, " some ".to_string())));
        }
        self.edited(source, edits)
    }

    /// The forms offered for a statement that starts from nothing definite.
    pub(super) fn offers(&self, source: &str) -> Vec<String> {
        let required = self.from_all(source, true);
        let optional = self.from_all(source, false);
        if required == optional {
            vec![required]
        } else if self.says_some {
            vec![required]
        } else {
            vec![required, optional]
        }
    }

    /// The statement as written, without the words left out.
    pub(super) fn as_written(&self, source: &str) -> String {
        self.edited(source, Vec::new())
    }

    /// The statement as written, on one line, cut to a length a message can
    /// quote.
    fn quoted(&self, source: &str) -> String {
        let (start, end) = self.span;
        crate::diagnostic::Diagnostic::quote(&source[start..end])
    }
}

fn refusal(message: String, span: pest::Span<'_>) -> Error<Rule> {
    Error::new_from_span(ErrorVariant::CustomError { message }, span)
}

/// The longest statement written out again in an offer.
const OFFER_MAX: usize = 160;

/// What to name the definite starts with in a message.
const STARTS: &str = "a name such as `\"main\"`, a glob such as `g\"vfs_*\"`, or a source such \
                      as `search(\"…\")` or `#label`";

/// The refusal of a top-level statement that starts from nothing definite.
pub(super) fn starts_from_nothing(
    statement: &Statement,
    written: &Written,
    source: &str,
) -> Error<Rule> {
    let offers = written.offers(source);
    let offered = match offers.as_slice() {
        // A statement too long to be written out again in a message is told
        // what to write.
        offers if offers.iter().any(|offer| offer.chars().count() > OFFER_MAX) => {
            "write `all where` in front of its tests, and `some` in front of each statement of \
             its braces that must find something"
                .to_string()
        }
        [required, optional] => format!(
            "write `{required}` (each kept only if its braces find something) or \
             `{optional}` (each, with what its braces find)"
        ),
        [one] if one.contains('{') => format!("write `{one}`"),
        [one] => format!("write `{one}` (budget-bounded)"),
        _ => unreachable!("one or two offers"),
    };
    refusal(
        format!(
            "`{}` starts from nothing definite, so it selects nothing: no statement in it names \
             a start ({STARTS}).  To start from every match, {offered}",
            written.quoted(source)
        ),
        statement.command().span().as_pest_span(),
    )
}

/// The refusal of a drawn statement that starts from nothing definite: it is
/// selected by itself, and nothing in it says where to start.
pub(super) fn drawn_starts_from_nothing(statement: &Statement) -> Error<Rule> {
    debug_assert!(matches!(statement.kind(), ChildKind::Drawn(_)));
    let span = statement.command().span();
    refusal(
        format!(
            "`{}` starts from nothing definite, so it selects nothing: a forced statement is \
             selected by itself, as a top-level statement is, and no statement in it names a \
             start ({STARTS})",
            crate::diagnostic::Diagnostic::quote(span.as_str())
        ),
        span.as_pest_span(),
    )
}

/// The refusal of `some` or `no` on a top-level statement: the word says how
/// a statement selects its parent, and a top-level statement has none.  For
/// `some`, the offer is the statement without the word, started from every
/// match when it names nothing; `no`'s text says where to write it instead.
pub(super) fn selects_with_no_parent(
    selects: Selects,
    statement_names_a_start: bool,
    written: &Written,
    source: &str,
    place: pest::Span<'_>,
) -> Error<Rule> {
    let tail = match selects {
        Selects::Some => {
            let offer = if statement_names_a_start {
                format!("write `{}`", written.as_written(source))
            } else {
                format!(
                    "to start from every match, write `{}`; to test a parent, write the \
                     statement in its braces",
                    written.from_all(source, false)
                )
            };
            format!("a top-level statement has no parent to require it: {offer}")
        }
        Selects::No => "a top-level statement has no parent: to test a parent, write the \
                        statement in its braces"
            .to_string(),
    };
    refusal(
        format!("`{}` {}, and {tail}", selects.word(), selects.clause()),
        place,
    )
}
