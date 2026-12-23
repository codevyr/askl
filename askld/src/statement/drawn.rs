//! The fourth kind of child: a statement whose line to its parent is drawn
//! by the query, not read from the index.
//!
//! **A child is required, optional, or drawn.**
//! The first two are the parent-child relation of the engine: law 8
//! ([`super::core`]) sorts them into [`super::Role::Required`] and
//! [`super::Role::Optional`] (an *echo*, `{ }`, is an optional statement that can only
//! show what its neighbour found), and the core's read narrows one end by
//! the other.  A statement written with
//! `forced` (decisions 15 and 16) is none of these:
//!
//! - **It is selected by itself**, as a top-level statement would be: its
//!   own words, its own children, its label uses.  Its parent's rows bound
//!   nothing of its read.
//! - **It requires nothing.**  It narrows neither end: its parent keeps
//!   every row it has whatever the forced statement matches, and the forced
//!   statement keeps its rows whatever its parent matches.  It bridges
//!   nothing in law 8: it is a component of its own.
//! - **Its line is drawn at assembly**, from every row of the parent to
//!   every row of the statement, stating what its `forced` says
//!   ([`DrawnLine`]).  No relationship word applies to it: one written beside
//!   `forced` is refused, offering `forced( … )`, and a `context`
//!   relationship of its block does not reach it (`DECISIONS.md` §4b, roadmap
//!   unit L4b), so what its `forced( … )` states is what is drawn.
//!
//! So the engine's [`Hierarchy`](crate::hierarchy::Hierarchy) does not hold
//! a drawn statement: its `parent()` is `None` and its parent's `children()`
//! leave it out, and every walk of the parent-child relation (dependency
//! edges, law 8, scopes, probes, notices) passes it by without a test of its
//! own.  What it is drawn from is [`super::Statement::drawn_from`].

use super::{DrawnReference, Statement};
use crate::cfg::SymbolNodeId;
use crate::execution_context::ExecutionContext;
use crate::relationship::DrawnLine;
use index::roles::Stated;
use index::symbols::{FileId, Occurrence, SymbolId, SymbolInstanceId};
use std::rc::Rc;

/// How a statement stands to its parent.  Every statement the parser makes
/// is one of these; a top-level statement is `Plain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildKind {
    /// Required or optional, as law 8 decides ([`super::Role`]).
    Plain,
    /// Written with `some` (decision 7): required whatever it names; the parent is kept only if it relates to some row of it by
    /// the line the statement names ([`super::role::starts`]).
    Some,
    /// Written with `no` (`DECISIONS.md` §4j): the parent keeps a row only
    /// when no line its relationship word admits runs from it to a row of
    /// this statement.  The statement and its subtree start nothing for the
    /// parent: they are resolved by themselves, as a component of their own
    /// ([`super::role::starts`]), and nothing in them is drawn.
    No,
    /// Written with `forced`: the line from the parent is drawn, and states
    /// this.
    Drawn(DrawnLine),
}

/// THE WORD IN FRONT OF A STATEMENT IN BRACES THAT SAYS HOW THE STATEMENT
/// SELECTS ITS PARENT: `some` (the parent is kept when the statement finds
/// something) or `no` (when it finds nothing).  One record of the parser
/// (`ParserContext::write_selects`), and one set of refusals, each begun by
/// the word's own clause ([`Selects::clause`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selects {
    Some,
    No,
}

impl Selects {
    /// The word as written.
    pub fn word(self) -> &'static str {
        match self {
            Selects::Some => "some",
            Selects::No => "no",
        }
    }

    /// What the word does to its statement, as every refusal of it says it:
    /// "`some` makes a statement required, and …".
    pub fn clause(self) -> &'static str {
        match self {
            Selects::Some => "makes a statement required",
            Selects::No => "keeps a parent only when it has no such child",
        }
    }

    /// The kind of child the word makes.
    pub fn kind(self) -> ChildKind {
        match self {
            Selects::Some => ChildKind::Some,
            Selects::No => ChildKind::No,
        }
    }
}

/// The lines every drawn statement of `statements` draws.
///
/// A line sits at its parent row's own range, as a reference written there
/// would: one per pair of rows and per row of the line.  Both ends are in
/// the answer by construction: they are the two statements' selections.
///
/// (Until unit L4b the relationship in force for the statement was applied
/// to the line, and a notice said when it passed the line over: "`forced
/// "x"` draws a line that states nothing, and `calls` passed over it".  No
/// relationship reaches a drawn statement any more, so nothing can pass a
/// line over and the notice is gone.)
pub(super) fn drawn_references(
    statements: &[Rc<Statement>],
    ctx: &ExecutionContext,
) -> Vec<DrawnReference> {
    let mut references = Vec::new();
    for statement in statements {
        let ChildKind::Drawn(line) = statement.kind() else {
            continue;
        };
        let Some(parent) = statement.drawn_from() else {
            continue;
        };
        let rows = line.rows();
        let (Some(from), Some(to)) = (parent.get_selection(ctx), statement.get_selection(ctx))
        else {
            continue;
        };
        for parent_node in from.nodes.iter() {
            let Some(offset_range) = crate::offset_range::range_bounds_to_offsets(
                &parent_node.symbol_instance.offset_range,
            ) else {
                continue;
            };
            for child_node in to.nodes.iter() {
                for &(roles, relation) in &rows {
                    references.push(DrawnReference {
                        from: SymbolNodeId {
                            symbol_id: SymbolId::new(parent_node.symbol.id),
                            instance_id: SymbolInstanceId::new(parent_node.symbol_instance.id),
                        },
                        to: SymbolNodeId {
                            symbol_id: SymbolId::new(child_node.symbol.id),
                            instance_id: SymbolInstanceId::new(child_node.symbol_instance.id),
                        },
                        occurrence: Occurrence {
                            file: FileId::new(parent_node.object.id),
                            offset_range: offset_range.clone(),
                        },
                        stated: Stated::of(roles, relation),
                    });
                }
            }
        }
    }
    references
}
