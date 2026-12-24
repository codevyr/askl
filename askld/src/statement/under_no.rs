//! WHAT STANDS INSIDE `no` AND WOULD DO NOTHING THERE IS REFUSED
//! (`DECISIONS.md` §4j choice 6; the texts are the owner's, "The texts of
//! `no`'s refusals", 2026-12-23).
//!
//! A `no` child and its subtree are resolved by themselves, and nothing in
//! them is drawn (choice 7).  So:
//!
//! - **an optional statement** inside `no` would only list what its
//!   neighbour relates to, and what it lists is never shown: it is part of
//!   no test.  Which statements are optional is the one rule of law 8
//!   ([`super::role`]), applied to the `no` statement's own component: the
//!   `no` statement starts it, and every statement of its subtree that
//!   neither starts nor lies between two that do would only list.  The
//!   offer puts `some` in front of it;
//! - **a label** defined inside `no` would label rows the answer never
//!   shows.  A label USE is a source and stays: it names what to test;
//! - **`forced`** inside `no` would draw from rows the answer never shows
//!   (`DECISIONS.md` §4j, "The law of braces under `no`", 2026-12-24): the
//!   offer is the statement beside the `no` statement, drawn from the
//!   parent that is kept, or in braces there, from what it relates to.
//!
//! The three are one reason (`27-chair.md`): what stands in braces acts on
//! the rows of the statement the braces follow, and a `no` statement that
//! keeps its parent has no rows, so only what takes part in the test does
//! anything; the rest is refused.
//!
//! `quiet` in braces is refused by the general text wherever it stands
//! (`super::parse`), so nothing is added for it here.

use super::core::Role;
use super::Statement;
use crate::parser::Rule;
use pest::error::{Error, ErrorVariant};
use std::rc::Rc;

fn refusal(message: String, span: pest::Span<'_>) -> Error<Rule> {
    Error::new_from_span(ErrorVariant::CustomError { message }, span)
}

/// The first of what does nothing inside the `no` statement `no`, in the
/// order written: of each statement of its subtree, a label defined on it,
/// the word `forced` on it, or that it would only list.  One reason for the
/// three (`27-chair.md`, consequence 2): a `no` statement that keeps its
/// parent has no rows, so in its braces only what takes part in the test
/// does anything.
pub(super) fn refuse_what_does_nothing(no: &Rc<Statement>) -> Result<(), Error<Rule>> {
    // The `no` statement's component, in the order written, with each
    // statement's parent in it.  Read off the braces as written: this runs
    // when the `no` statement is parsed, before the statements of the query
    // are linked to their parents (`Hierarchy::parent` answers nothing yet),
    // so the records of `super::core_records` would have no lines at all and
    // every statement that names nothing would look like a listing (a
    // middle hop with a start below it among them).  The `no` statement's
    // parent is outside the list, so the records start from it; a `no`
    // inside it is a component of its own, cut from its parent here as
    // there.  Label uses are not lines here: a label defined inside `no` is
    // refused below, and a use of an earlier statement's label is a source.
    fn collect(
        statement: &Rc<Statement>,
        parent: Option<usize>,
        out: &mut Vec<(Rc<Statement>, Option<usize>)>,
    ) {
        let at = out.len();
        out.push((statement.clone(), parent));
        for child in statement.scope().statements() {
            if child.is_context_line() {
                continue;
            }
            let parent = (!matches!(child.kind(), super::ChildKind::No)).then_some(at);
            collect(&child, parent, out);
        }
    }
    let mut written = Vec::new();
    collect(no, None, &mut written);
    let records: Vec<super::core::CoreRecord> = written
        .iter()
        .map(|(statement, parent)| super::core::CoreRecord {
            starts: statement.starts(),
            parent: *parent,
            uses: Vec::new(),
        })
        .collect();
    let subtree: Vec<Rc<Statement>> = written.into_iter().map(|(s, _)| s).collect();
    let roles = super::role::roles(&records);
    for (statement, role) in subtree.iter().zip(roles) {
        let command = statement.command();
        for verb in command.all_verbs() {
            if let Some(label) = verb.as_labeler().and_then(|l| l.get_label()) {
                return Err(refusal(
                    format!(
                        "`@{label}` under `no` would label rows the answer never shows: label a \
                         statement outside `no`"
                    ),
                    verb.span(),
                ));
            }
        }
        if let Some(forced) = statement.forced_word() {
            let words = command.name();
            let word = forced.sub_span(forced.start(), forced.start() + "forced".len());
            return Err(refusal(
                format!(
                    "`{words}` under `no` would draw from rows the answer never shows: write \
                     `{words}` or `{{ {words} }}` beside the `no` statement"
                ),
                word.as_pest_span(),
            ));
        }
        if role == Role::Optional {
            let words = command.name();
            return Err(refusal(
                format!(
                    "`{words}` under `no` only lists, and nothing under `no` is shown: write \
                     `some {words}` to make it part of the test"
                ),
                command.place().as_pest_span(),
            ));
        }
    }
    Ok(())
}
