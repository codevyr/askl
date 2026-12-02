//! The fourth kind of child: a statement whose line to its parent is drawn
//! by the query, not read from the index.
//!
//! **A child is a condition on its parent, a listing around it, or drawn.**
//! The first two are the parent-child relation of the engine: law 8
//! ([`super::core`]) sorts them into [`super::Role::Core`] and
//! [`super::Role::Listing`] (an *echo*, `{ }`, is a listing that can only
//! show what its neighbour found), and the notifications of the worklist
//! narrow or seed one end from the other.  A statement written with
//! `forced` (decisions 15 and 16) is none of these:
//!
//! - **It is selected by itself**, as a top-level statement would be: its
//!   own words, its own children, its label uses.  Its parent's rows bound
//!   nothing of its read.
//! - **It is no condition.**  It narrows neither end: its parent keeps
//!   every row it has whatever the forced statement matches, and the forced
//!   statement keeps its rows whatever its parent matches.  It bridges
//!   nothing in law 8: it is a component of its own.
//! - **Its line is drawn at assembly**, from every row of the parent to
//!   every row of the statement, stating what its `forced` says
//!   ([`DrawnLine`]), and every relationship word in force for the statement
//!   is applied to that line as to rows read from the index.
//!
//! So the engine's [`Hierarchy`](crate::hierarchy::Hierarchy) does not hold
//! a drawn statement: its `parent()` is `None` and its parent's `children()`
//! leave it out, and every walk of the parent-child relation (dependency
//! edges, law 8, scopes, probes, notices) passes it by without a test of its
//! own.  What it is drawn from is [`super::Statement::drawn_from`].

use super::{DrawnReference, Statement};
use crate::cfg::SymbolNodeId;
use crate::diagnostic::Diagnostic;
use crate::execution_context::ExecutionContext;
use crate::relationship::DrawnLine;
use index::roles::Stated;
use index::symbols::{FileId, Occurrence, SymbolId, SymbolInstanceId};
use std::rc::Rc;

/// How a statement stands to its parent.  Every statement the parser makes
/// is one of these; a top-level statement is `Plain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildKind {
    /// A condition or a listing, as law 8 decides ([`super::Role`]).
    Plain,
    /// Written with `some` (decision 7): a condition on its parent whatever
    /// it names; the parent is kept only if it relates to some row of it by
    /// the line the statement names ([`super::condition::starts`]).
    Some,
    /// Written with `forced`: the line from the parent is drawn, and states
    /// this.
    Drawn(DrawnLine),
}

/// The lines every drawn statement of `statements` draws, and a notice for
/// each one whose relationship admitted none of its rows.
///
/// A line sits at its parent row's own range, as a reference written there
/// would: one per pair of rows and per row of the line that the
/// relationship in force for the statement admits.  Both ends are in the
/// answer by construction: they are the two statements' selections.
pub(super) fn drawn_references(
    statements: &[Rc<Statement>],
    ctx: &ExecutionContext,
) -> (Vec<DrawnReference>, Vec<Diagnostic>) {
    let mut references = Vec::new();
    let mut notices = Vec::new();
    for statement in statements {
        let ChildKind::Drawn(line) = statement.kind() else {
            continue;
        };
        let Some(parent) = statement.drawn_from() else {
            continue;
        };
        let edge = statement.edge_expr().row_test();
        let rows: Vec<(i16, i16)> = line
            .rows()
            .into_iter()
            .filter(|&(roles, relation)| {
                edge.refs().is_some_and(|test| test.admits(roles, relation))
            })
            .collect();
        if rows.is_empty() {
            notices.push(passed_over(statement, line));
            continue;
        }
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
    (references, notices)
}

/// The notice of a drawn line its relationship passed over: what the line
/// states, the words that passed it over, and, when the line states nothing
/// and the relationship names a word a line can state, the `forced` to write.
fn passed_over(statement: &Statement, line: &DrawnLine) -> Diagnostic {
    let own = statement.command().own_words();
    let written = |forced: String| match &own {
        Some(words) => format!("{forced} {words}"),
        None => forced,
    };
    let relationship = statement.relationship();
    let asked = relationship
        .written()
        .unwrap_or_else(|| "the relationship in force".to_string());
    let states = match line.states() {
        Some(words) => format!("states `{words}`"),
        None => "states nothing".to_string(),
    };
    let mut message = format!(
        "`{}` draws a line that {states}, and `{asked}` passed over it",
        written(line.written())
    );
    if line.states().is_none() {
        if let Some(word) = relationship.words().iter().find(|word| !word.is_has()) {
            let meant = DrawnLine::of([*word]).expect("not `has`");
            message.push_str(&format!(": write `{}`", written(meant.written())));
        }
    }
    let span = statement.command().query_statement_span().clone();
    Diagnostic::passed_over(span, message)
}
