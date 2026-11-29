//! Notice 2: a relation word asked of rows none of which can be its source.

use std::rc::Rc;

use index::db_diesel::{
    CompositeFilter, NodePredicate, SymbolTypeMixin, SYMBOL_TYPE_FIELD, SYMBOL_TYPE_MACRO,
};
use index::roles::Relation;

use super::{bound, ids_leaf, rows};
use crate::cfg::ControlFlowGraph;
use crate::diagnostic::Diagnostic;
use crate::execution_context::ExecutionContext;
use crate::relationship::{self, Word};
use crate::statement::Statement;

/// The only kind of symbol a relation can start at, and how to say so.
fn source_of(relation: Relation) -> (i32, &'static str) {
    match relation {
        Relation::Declares => (SYMBOL_TYPE_MACRO, "only a macro declares"),
        Relation::Holds => (
            SYMBOL_TYPE_FIELD,
            "only a slot holds (a field, or an interface method)",
        ),
    }
}

/// Notice 2: a relation word asked of rows none of which can be its source.
pub(super) async fn not_a_source(
    parent: &Rc<Statement>,
    relation_words: &[(Word, Relation)],
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<String>> {
    // Said of a source somebody named.  A parent that was itself derived
    // through this edge has no rows of its own to be the wrong kind.
    let (Some(parent_rows), Some(parent_words)) = (rows(parent, ctx), parent.command().own_words())
    else {
        return Ok(None);
    };
    let mut reasons = Vec::new();
    for (_, relation) in relation_words {
        let (source_type, only) = source_of(*relation);
        let of_the_kind = NodePredicate::and(vec![
            ids_leaf(bound(&parent_rows)),
            CompositeFilter::leaf(SymbolTypeMixin::new(source_type)),
        ]);
        if cfg
            .index
            .has_symbol_matching(&of_the_kind, &ctx.eph)
            .await?
        {
            // Some row could be a source: the emptiness is a fact about the
            // code, not about the word.
            return Ok(None);
        }
        reasons.push(only);
    }
    if reasons.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!(
        "`{}` related nothing: {}, and `{}` selects none",
        relationship::join(relation_words.iter().map(|(word, _)| word.text())),
        reasons.join("; "),
        Diagnostic::quote(&parent_words),
    )))
}
