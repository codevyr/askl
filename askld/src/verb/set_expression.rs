//! THE RECORD OF A SET EXPRESSION (`DECISIONS.md` §4j and "The set steps",
//! stage 28; roadmap unit ST1a).
//!
//! `union`, `minus` and `intersect` work on rows and never test a parent.
//! A set expression is the head of a statement: the statement's other words
//! (`where`, `symbol`, a relationship word, `some`, `no`, `forced`) and its
//! braces act on the expression's result.  `minus` and `intersect` compare a
//! key: by default the row's symbol; with `instances( … )` on the right side,
//! the row itself.
//!
//! ```text
//! A union B                the rows of either
//! A minus B                the rows of A whose symbol is not among B's
//! A minus instances(B)     the rows of A that are not rows of B
//! A intersect B            the rows of A and of B whose symbol is among the other's
//! A intersect instances(B) the rows that are in both
//! ```
//!
//! The parser (`verb/source.rs`) checks the expression and writes this
//! record on the statement's command; the IR (`plan::build`) prints one set
//! step per word; the reference evaluator (`reference_answer::set_steps`)
//! computes it.  Every step is binary: a chain of one word is read left to
//! right (`#a minus #b minus #c` is `(#a minus #b) minus #c`; `union` and
//! `intersect` give one result under either grouping).
//!
//! THE ENGINE RUNS THEM (unit ST1b, `crate::statement::set_value`): a
//! `union` of unfiltered sources as before, every source a selector of the
//! statement under the statement's filter; a `minus`, an `intersect`, and a
//! source filtered in its own parentheses as an operand (`#x union (#y where
//! func)`) need a value per operand ([`SetExpression::needs_values`]), each
//! read first, then combined, the result the statement's source.

use crate::span::Span;
use index::db_diesel::CompositeFilter;

/// A set word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SetWord {
    Union,
    Minus,
    Intersect,
}

impl SetWord {
    pub fn word(self) -> &'static str {
        match self {
            SetWord::Union => "union",
            SetWord::Minus => "minus",
            SetWord::Intersect => "intersect",
        }
    }
}

/// A set expression as written, checked.
#[derive(Debug, Clone)]
pub enum SetExpression {
    /// A source of the statement, by where it is written: the source
    /// (`Verb::is_source`) among the statement's verbs whose span starts at
    /// `at`.
    Operand {
        at: usize,
        /// As written.
        text: String,
        /// It is `all` written in braces: what the parent relates to.  It
        /// stands only as the left side of `minus` (the parser refuses it
        /// elsewhere), and holds no start.
        all_in_braces: bool,
    },
    /// An operand filtered in its own parentheses (`(#y where func)`): the
    /// tests filter this operand only.  (The filter of the whole expression,
    /// `(#x minus #y) where func`, is the statement's, and no part of this
    /// record.)
    Filtered {
        inner: Box<SetExpression>,
        filter: Vec<CompositeFilter>,
        /// As written, parentheses included.
        text: String,
    },
    Step {
        word: SetWord,
        /// Where the word is written.
        at: Span,
        left: Box<SetExpression>,
        right: Box<SetExpression>,
        /// The right side is written `instances( … )`: `minus` and
        /// `intersect` compare exact instances, not symbols.
        instances: bool,
    },
}

impl SetExpression {
    /// Whether the statement needs a value per operand (unit ST1b): a step
    /// that compares (`minus`, `intersect`), or an operand filtered in its
    /// own parentheses.  A `union` of unfiltered sources does not: every
    /// source of it is a selector of the statement, read under the
    /// statement's filter, which is what a union of whole sources means.
    pub fn needs_values(&self) -> bool {
        match self {
            SetExpression::Operand { .. } => false,
            SetExpression::Filtered { .. } => true,
            SetExpression::Step {
                word, left, right, ..
            } => *word != SetWord::Union || left.needs_values() || right.needs_values(),
        }
    }

    /// Whether it compares (`minus` or `intersect` somewhere).
    pub fn compares(&self) -> bool {
        match self {
            SetExpression::Operand { .. } => false,
            SetExpression::Filtered { inner, .. } => inner.compares(),
            SetExpression::Step {
                word, left, right, ..
            } => *word != SetWord::Union || left.compares() || right.compares(),
        }
    }

    /// The expression as written (a step's operands as written, a nested
    /// step in parentheses).
    pub fn text(&self) -> String {
        match self {
            SetExpression::Operand { text, .. } | SetExpression::Filtered { text, .. } => {
                text.clone()
            }
            SetExpression::Step {
                word,
                left,
                right,
                instances,
                ..
            } => {
                let side = |e: &SetExpression, chain: bool| match e {
                    SetExpression::Step { word: w, .. } if !(chain && w == word) => {
                        format!("({})", e.text())
                    }
                    _ => e.text(),
                };
                let right = side(right, false);
                let right = if *instances {
                    format!("instances({})", unparenthesised(&right))
                } else {
                    right
                };
                format!("{} {} {right}", side(left, true), word.word())
            }
        }
    }

    /// Whether the expression holds a start (`28-lens-d.md` L5): `union` when
    /// every operand does, `minus` when its left side does, `intersect` when
    /// either does.  `operand_starts` says it of a source, by its position.
    pub fn holds_a_start(&self, operand_starts: &dyn Fn(usize) -> bool) -> bool {
        match self {
            SetExpression::Operand {
                at, all_in_braces, ..
            } => !all_in_braces && operand_starts(*at),
            SetExpression::Filtered { inner, .. } => inner.holds_a_start(operand_starts),
            SetExpression::Step {
                word, left, right, ..
            } => match word {
                SetWord::Union => {
                    left.holds_a_start(operand_starts) && right.holds_a_start(operand_starts)
                }
                SetWord::Minus => left.holds_a_start(operand_starts),
                SetWord::Intersect => {
                    left.holds_a_start(operand_starts) || right.holds_a_start(operand_starts)
                }
            },
        }
    }

    /// Whether it is one step at least (not a single source).
    pub fn is_step(&self) -> bool {
        matches!(self, SetExpression::Step { .. })
    }
}

/// `text` without the parentheses around the whole of it, if it has them.
pub fn unparenthesised(text: &str) -> &str {
    let inner = text.strip_prefix('(').and_then(|t| t.strip_suffix(')'));
    match inner {
        // The two parentheses must be a pair: `(a) union (b)` keeps its own.
        Some(inner) => {
            let mut depth = 0i32;
            for c in inner.chars() {
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth < 0 {
                            return text;
                        }
                    }
                    _ => {}
                }
            }
            inner
        }
        None => text,
    }
}
