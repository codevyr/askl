//! Notice 5: a relation word found nothing in an index that has no rows of
//! that relation.

use std::collections::BTreeMap;
use std::rc::Rc;

use index::db_diesel::NodePredicate;
use index::roles::Relation;

use super::{
    answered_nothing, bound, ids_leaf, names_nothing, predicate, recorded_by, rows, words,
};
use crate::cfg::ControlFlowGraph;
use crate::execution_context::ExecutionContext;
use crate::relationship::Word;
use crate::statement::Statement;

/// Notice 5: a relation word found nothing in an index that has no rows of
/// that relation.
///
/// Said of the projects the edge's rows are in, and only when the answer is
/// empty.  Whether such rows "would have been in the answer" cannot be asked
/// of rows that do not exist; what can be said is that this index was never
/// going to answer.
pub(super) async fn no_such_rows(
    child: &Rc<Statement>,
    parent: &Rc<Statement>,
    relation_words: &[(Word, Relation)],
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<String>> {
    // An end that answered nothing because its own words match nothing
    // anywhere is told that, and the index is not why.
    for statement in [child, parent] {
        if !answered_nothing(statement, ctx) || names_nothing(statement) {
            continue;
        }
        if let Some(own) = predicate(statement) {
            if !cfg.index.has_symbol_matching(&own, &ctx.eph).await? {
                return Ok(None);
            }
        }
    }
    let Some(from) = rows(parent, ctx).or_else(|| rows(child, ctx)) else {
        return Ok(None);
    };
    let states = cfg.index.what_projects_state().await?;
    let projects: std::collections::BTreeSet<i32> = cfg
        .index
        .instances_matching(&NodePredicate::new(ids_leaf(bound(&from))), &ctx.eph)
        .await?
        .into_iter()
        .map(|row| row.project)
        .collect();
    let mut lacking: BTreeMap<String, Vec<Relation>> = BTreeMap::new();
    for state in states.iter().filter(|s| projects.contains(&s.project)) {
        for (_, relation) in relation_words {
            if !state.has(*relation) {
                lacking
                    .entry(state.name.clone())
                    .or_default()
                    .push(*relation);
            }
        }
    }
    if lacking.is_empty() {
        return Ok(None);
    }
    let sentences: Vec<String> = lacking
        .into_iter()
        .map(|(project, relations)| {
            format!(
                "the `{project}` index has no {} rows: nothing in it records {}",
                relations
                    .iter()
                    .map(|relation| format!("`{}`", words(*relation).0))
                    .collect::<Vec<_>>()
                    .join(" or "),
                relations
                    .iter()
                    .map(|relation| recorded_by(*relation))
                    .collect::<Vec<_>>()
                    .join(" or "),
            )
        })
        .collect();
    Ok(Some(sentences.join("; ")))
}
