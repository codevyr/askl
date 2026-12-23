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
//!   shows.  A label USE is a source and stays: it names what to test.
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
/// order written: a label defined on it or in its subtree, then a statement
/// of its subtree that would only list.
pub(super) fn refuse_what_does_nothing(no: &Rc<Statement>) -> Result<(), Error<Rule>> {
    let mut subtree = vec![no.clone()];
    let _ = crate::scope::visit::<_, ()>(no.scope(), &mut |s| {
        subtree.push(s);
        Ok(true)
    });
    let subtree: Vec<Rc<Statement>> = subtree
        .into_iter()
        .filter(|s| !s.is_context_line())
        .collect();

    for statement in &subtree {
        for verb in statement.command().all_verbs() {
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
    }

    // The `no` statement's component: its parent is outside the list, so the
    // records start from it (and a `no` inside it is a component of its own).
    let roles = super::role::roles(&super::core_records(&subtree));
    for (statement, role) in subtree.iter().zip(roles) {
        if role == Role::Optional {
            let command = statement.command();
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
