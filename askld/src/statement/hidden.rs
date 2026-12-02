//! The hidden set of a statement, compiled into its filter (`DECISIONS.md`
//! §2 "Carrying" as narrowed by §4b; roadmap units L2d and L4b).
//!
//! A statement selects under the hiding words of the `context` lines around
//! it (its block's record, [`crate::statement::context::BlockContext`]) and
//! under its own.  HIDING WORDS ARE APPLIED IN ORDER, AND THE LAST WORD THAT
//! COVERS A SYMBOL DECIDES (decided by the user on 2026-12-02).  The order:
//!
//! 1. farther-out blocks first (each word has the depth it was written at,
//!    [`crate::verb::Hiding::level`]);
//! 2. within a block, the hiding words of its `context` lines as written:
//!    the lines in source order, the words of a line left to right;
//! 3. then the statement's own words, as written (they are one deeper than
//!    the lines of its block).
//!
//! A `context` line still holds for every statement of its block wherever
//! it stands among them: written order matters among hiding words only.
//!
//! Folded over that order, starting from "everything visible": `hide(X)`
//! hides what X selects; `unhide(B)` shows what B selects, by set (`"b"` out
//! of a hidden `package("test")`); a bare `unhide` shows everything.  With
//! `v` what is visible before a word,
//!
//! ```text
//! hide(X):    v := v AND NOT X
//! unhide(B):  v := v OR B          (nothing to do while v is TRUE)
//! unhide:     v := TRUE
//! ```
//!
//! so `hide(X) unhide(B)` is `NOT X OR B`, `unhide(B) hide(X)` is `NOT X`,
//! `hide(X) unhide` is nothing at all, and where nothing is shown again the
//! set is the `NOT X` of each hiding, in order, as it was.  Every word is
//! written once: the size of the compiled set is the size of what was
//! written, however the words are ordered.
//!
//! The terms are conjoined into the statement's filter, never an anchor: a
//! hidden set selects nothing, it leaves rows out of whatever the statement
//! selects or tests ([`crate::statement::predicate::StatementPredicate`]).
//! Being a part of the predicate, the hidden set is a part of every key made
//! from it: the SQL of every read (and so the result cache), the input hash
//! of a `search` layer and the scope a neighbour is read in.  Two statements
//! whose hidden sets differ (the same words in another order included, where
//! that gives another set) have different predicates; two whose compiled sets
//! are equal select the same rows.

use crate::command::Command;
use crate::verb::Hiding;
use index::db_diesel::CompositeFilter;

/// The terms the hidden set of `command` adds to its filter.
pub(crate) fn hidden_set(command: &Command) -> Vec<CompositeFilter> {
    compile(
        command
            .hiding_terms()
            .iter()
            .filter_map(|term| term.hiding())
            .collect(),
    )
}

/// `words` in the order they apply: by depth, outside in, and at one depth
/// as written.  The one order of the hidden set, for the record a notice
/// reads as well.
pub(crate) fn in_order(mut words: Vec<Hiding>) -> Vec<Hiding> {
    words.sort_by_key(|word| (word.level(), word.at()));
    words
}

/// The terms `words` compile to, folded in the order they apply: the one
/// rule of the hidden set, also for a notice that asks what some of a
/// statement's words hide on their own (`crate::statement::notices`).
pub(crate) fn compile(words: Vec<Hiding>) -> Vec<CompositeFilter> {
    // `visible` is v as a list of conjuncts; the empty list is TRUE.
    let mut visible: Vec<CompositeFilter> = Vec::new();
    for word in in_order(words) {
        match word {
            Hiding::Hide { hidden: not_x, .. } => visible.push(not_x),
            Hiding::Unhide { shown: None, .. } => visible.clear(),
            // Nothing is hidden: nothing to show again.
            Hiding::Unhide { shown: Some(_), .. } if visible.is_empty() => {}
            Hiding::Unhide { shown: Some(b), .. } => {
                let before = CompositeFilter::and(std::mem::take(&mut visible));
                visible.push(CompositeFilter::or(vec![before, b]));
            }
        }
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
        // An `unhide` above a hiding, or before it, does not reach it.
        let above = compiled(r#""a" { context unhide("x"); { context hide("x"); { } } }"#);
        assert!(!above.contains("Or"), "{above}");
        let before = compiled(r#""a" { context unhide("x") hide("x"); { } }"#);
        assert!(!before.contains("Or"), "{before}");
    }

    /// Within a block the words apply as written: an `unhide` after a
    /// `hide` on one line, or on a later line, reaches it (roadmap unit
    /// L4b).
    #[test]
    fn an_unhide_after_a_hiding_in_one_block_is_not_x_or_b() {
        for q in [
            r#""a" { context hide("x") unhide("y"); { } }"#,
            r#""a" { context hide("x"); context unhide("y"); { } }"#,
            r#""a" hide("x") unhide("y")"#,
        ] {
            let one = compiled(q);
            assert!(one.starts_with("[Or(["), "`{q}`: {one}");
        }
        // A bare `unhide` after a hiding drops it; a hiding after a bare
        // `unhide` stays.
        assert_eq!(compiled(r#""a" { context hide("x") unhide; { } }"#), "[]");
        let after = compiled(r#""a" { context unhide hide("x"); { } }"#);
        assert!(after.starts_with("[Not("), "{after}");
    }
}
