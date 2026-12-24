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
//! THE ENGINE RUNS `union` OF UNFILTERED SOURCES ONLY, until unit ST1b reads
//! the others ([`SetExpression::not_run_yet`]): every source of a union is
//! a selector of the statement and the statement's filter is every
//! source's, which is what a union of whole sources means.  A `minus`, an
//! `intersect`, and a source filtered in its own parentheses as an operand
//! (`#x union (#y where func)`) need a value per operand.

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
    /// The first step, in the order written, that the engine cannot run yet,
    /// and what it says of it.  `None`: a union of unfiltered sources, or a
    /// single source.
    pub fn not_run_yet(&self) -> Option<(Span, String)> {
        match self {
            SetExpression::Operand { .. } => None,
            SetExpression::Filtered { inner, .. } => inner.not_run_yet(),
            SetExpression::Step {
                word,
                at,
                left,
                right,
                ..
            } => {
                if let Some(found) = left.not_run_yet() {
                    return Some(found);
                }
                if *word != SetWord::Union {
                    return Some((
                        at.clone(),
                        format!(
                            "`{}` is not supported yet: the engine cannot run it",
                            word.word()
                        ),
                    ));
                }
                if let Some(found) = right.not_run_yet() {
                    return Some(found);
                }
                [left, right]
                    .into_iter()
                    .any(|side| matches!(**side, SetExpression::Filtered { .. }))
                    .then(|| {
                        (
                            at.clone(),
                            "`union` of a source filtered in its own parentheses is not \
                             supported yet: the engine cannot run it"
                                .to_string(),
                        )
                    })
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
