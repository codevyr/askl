//! The hidden set of a statement, compiled into its filter (`DECISIONS.md`
//! §2 "Carrying", roadmap unit L2d).
//!
//! A statement selects under the hiding words of the `context` lines around
//! it (its block's record, [`crate::statement::context::BlockContext`]) and
//! under its own.  Each word has the depth it was written at
//! ([`crate::verb::Hiding::level`]), and DEPTH IS THE ONLY ORDER:
//!
//! - a row is hidden when some `hide(X)` selects it and no `unhide` deeper
//!   than that `hide` shows it again: `unhide(B)` when B selects it, a bare
//!   `unhide` always;
//! - an `unhide` acts on what is hidden at a smaller depth only.  OPEN
//!   (L2d): a `hide` and an `unhide` at one depth (one `context` line, the
//!   lines of one block, or one statement's own words) do not meet: the
//!   `unhide` shows again what is hidden farther out, and the `hide` hides
//!   for the block or statement all the same.  The decisions give the bare
//!   form as "shows again everything hidden outside the block", and position
//!   decides nothing in a block; the one thing at one depth is written into
//!   the hiding itself, `hide(package("a") and not package("a/b"))`.
//!
//! The visible rows, from the outermost depth in: with `v` what is visible
//! after the depths before `d`, `H` the hidings at `d` and `U` what the
//! `unhide`s at `d` show again,
//!
//! ```text
//! v(d) = NOT H(d) AND (U(d) OR v(d-1))      v(before the first) = TRUE
//! ```
//!
//! so one hiding with an `unhide` below it is `NOT X OR B`, a bare `unhide`
//! drops everything farther out, and where nothing is shown again the set is
//! the `NOT X` of each hiding, outside in, as it was.  Every entry is
//! written once: the size of the compiled set is the size of what was
//! written, however many depths there are.
//!
//! The terms are conjoined into the statement's filter, never an anchor: a
//! hidden set selects nothing, it leaves rows out of whatever the statement
//! selects or tests ([`crate::statement::predicate::StatementPredicate`]).
//! Being a part of the predicate, the hidden set is a part of every key made
//! from it: the SQL of every read (and so the result cache), the input hash
//! of a `search` layer and the scope a neighbour is read in.  Two statements
//! whose hidden sets differ (the same words at other depths included) have
//! different predicates; two whose compiled sets are equal select the same
//! rows.

use crate::command::Command;
use crate::verb::Hiding;
use index::db_diesel::CompositeFilter;

/// The terms the hidden set of `command` adds to its filter, outside in.
pub(crate) fn hidden_set(command: &Command) -> Vec<CompositeFilter> {
    compile(
        command
            .hiding_terms()
            .iter()
            .filter_map(|term| term.hiding())
            .collect(),
    )
}

/// The terms `words` compile to, outside in: the one rule of the hidden
/// set, also for a notice that asks what some of a statement's words hide
/// on their own (`crate::statement::notices`).
pub(crate) fn compile(mut words: Vec<Hiding>) -> Vec<CompositeFilter> {
    // Stable: the words of one depth stay in the order they were written.
    words.sort_by_key(Hiding::level);

    // `visible` is v(d) as a list of conjuncts; the empty list is TRUE.
    let mut visible: Vec<CompositeFilter> = Vec::new();
    let mut at = 0;
    while at < words.len() {
        let level = words[at].level();
        let end = at
            + words[at..]
                .iter()
                .take_while(|w| w.level() == level)
                .count();
        let mut hidden = Vec::new();
        let mut shown = Vec::new();
        let mut shows_everything = false;
        for word in &words[at..end] {
            match word {
                Hiding::Hide { hidden: not_x, .. } => hidden.push(not_x.clone()),
                Hiding::Unhide { shown: Some(b), .. } => shown.push(b.clone()),
                Hiding::Unhide { shown: None, .. } => shows_everything = true,
            }
        }
        if shows_everything {
            visible.clear();
        } else if !shown.is_empty() && !visible.is_empty() {
            let farther = CompositeFilter::and(std::mem::take(&mut visible));
            let mut either = vec![farther];
            either.extend(shown);
            visible.push(CompositeFilter::or(either));
        }
        visible.extend(hidden);
        at = end;
    }
    visible
}

#[cfg(test)]
mod tests {
    use super::hidden_set;
    use crate::parser::parse;
    use crate::statement::Statement;
    use std::rc::Rc;

    /// The hidden set of the deepest first statement of `query`, as text.
    fn compiled(query: &str) -> String {
        let root = parse(query).unwrap_or_else(|e| panic!("`{query}` parses: {e}"));
        let mut deepest: Rc<Statement> = root;
        while let Some(next) = deepest.scope().statements().next() {
            deepest = next;
        }
        format!("{:?}", hidden_set(deepest.command()))
    }

    #[test]
    fn nothing_shown_again_is_a_not_per_hiding_outside_in() {
        let two = compiled(r#""a" { context hide("x"); { context hide("y") } }"#);
        assert!(two.find("\"x\"") < two.find("\"y\""), "{two}");
        assert!(!two.contains("Or"), "{two}");
        assert_eq!(compiled(r#""a" { { } }"#), "[]");
    }

    #[test]
    fn an_unhide_below_a_hiding_is_not_x_or_b() {
        let one = compiled(r#""a" { context hide("x"); { context unhide("y"); { } } }"#);
        assert!(one.starts_with("[Or(["), "{one}");
        // A bare `unhide` drops what is hidden farther out.
        assert_eq!(
            compiled(r#""a" { context hide("x"); { context unhide; { } } }"#),
            "[]"
        );
        // An `unhide` above a hiding, or beside it, does not reach it.
        let above = compiled(r#""a" { context unhide("x"); { context hide("x"); { } } }"#);
        assert!(!above.contains("Or"), "{above}");
        let beside = compiled(r#""a" { context hide("x") unhide("x"); { } }"#);
        assert!(!beside.contains("Or"), "{beside}");
    }
}
