//! Notice 4: a role word found nothing, every reference to the target states
//! what it does, and a slot holds the target.

use std::rc::Rc;

use index::db_diesel::{NodePredicate, Traversal};
use index::edge::{Edge, RefTest};
use index::roles::Relation;

use super::{answered_nothing, bound, ids_leaf, predicate, role_words, rows};
use crate::cfg::ControlFlowGraph;
use crate::diagnostic::Diagnostic;
use crate::execution_context::ExecutionContext;
use crate::relationship::Relationship;
use crate::statement::Statement;

/// Notice 4: a role word found nothing, every reference to the target states
/// what it does, and a slot holds the target.
///
/// `calls` is literal: a call through `ops->read(...)` is a call of the slot.
/// So "who calls `my_read`" is empty for every function that is only ever
/// stored in a table, which is most of a kernel.  The answer is right and the
/// question was one hop short; it says where the hop is.
pub(super) async fn held_by_a_slot(
    child: &Rc<Statement>,
    parent: &Rc<Statement>,
    asked_for: &Relationship,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<String>> {
    // Upward only: the parent answered nothing and the child was named.
    if !answered_nothing(parent, ctx) {
        return Ok(None);
    }
    let (Some(targets), Some(target_words)) = (rows(child, ctx), child.command().own_words())
    else {
        return Ok(None);
    };
    if let Some(own) = predicate(parent) {
        if !cfg.index.has_symbol_matching(&own, &ctx.eph).await? {
            return Ok(None);
        }
    }
    // What holds the target: relation rows belong to their source only, so
    // this reads the slots and nothing around them.
    let slots = cfg
        .index
        .find_parent_instance_ids(
            &targets,
            child.stands_for_symbols(),
            parent.stands_for_symbols(),
            Edge::references(RefTest::relation(Relation::Holds)),
            &Traversal::default(),
            &NodePredicate::and(vec![]),
            None,
            &ctx.eph,
        )
        .await?
        .ids;
    if slots.is_empty() {
        return Ok(None);
    }
    let cut = slots.is_cut();
    let names = cfg
        .index
        .symbol_names_matching(&NodePredicate::new(ids_leaf(bound(&slots))), &ctx.eph)
        .await?;
    if names.is_empty() {
        return Ok(None);
    }

    const SHOWN: usize = 3;
    let words = role_words(asked_for);
    let one = names.len() == 1 && !cut;
    let mut listed = names
        .iter()
        .take(SHOWN)
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > SHOWN {
        if cut {
            listed.push_str(" and more");
        } else {
            listed.push_str(&format!(" and {} more", names.len() - SHOWN));
        }
    }
    let target = Diagnostic::quote(&target_words);
    let source = parent.command().own_words();
    let source = source.as_deref().map(Diagnostic::quote);
    Ok(Some(format!(
        "nothing{} {} `{target}` directly; {listed} {} it (`⇢`): \
         `{}{{ {} field {{ holds {target} }} }}` goes through the slot",
        source
            .as_deref()
            .map(|s| format!(" matching `{s}`"))
            .unwrap_or_default(),
        words.roles,
        if one { "holds" } else { "hold" },
        source
            .as_deref()
            .map(|s| format!("{s} "))
            .unwrap_or_default(),
        words.roles,
    )))
}
