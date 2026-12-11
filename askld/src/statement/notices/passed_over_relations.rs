//! Notice 1: the relation rows an edge that asked for `refs` passed over.

use std::rc::Rc;

use index::db_diesel::{Drivers, NodePredicate};
use index::edge::{Edge, RefTest, Relations};
use index::roles::Relation;

use super::{
    answered_nothing, bound, ids_leaf, predicate, recorded_by, related, rows, words, Asked,
};
use crate::cfg::ControlFlowGraph;
use crate::diagnostic::Diagnostic;
use crate::execution_context::ExecutionContext;
use crate::relationship::Relationship;
use crate::statement::Statement;

/// One relation a `refs` passed over, as found.
struct Found {
    relation: Relation,
    names: Vec<String>,
    at_least: bool,
}

/// "a", "a and b", "a, b and c".
fn listed(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// What the words of an expression list, each with its mark, in the order
/// written: "containment (`▸`) and ordinary references (`→`)".
fn what_it_lists(asked: &Relationship) -> String {
    let mut items: Vec<String> = Vec::new();
    for word in asked.words() {
        let item = if word.is_has() {
            "containment (`▸`)".to_string()
        } else if let Some(relation) = word.relation() {
            format!("{} (`{}`)", recorded_by(relation), words(relation).1)
        } else {
            // `refs`, or a role word beside it: a reference a token makes.
            "ordinary references (`→`)".to_string()
        };
        if !items.contains(&item) {
            items.push(item);
        }
    }
    listed(&items)
}

/// Notice 1: the relation rows an edge that asked for `refs` passed over.
pub(super) async fn passed_over_relations(
    child: &Rc<Statement>,
    parent: &Rc<Statement>,
    asked_for: &Relationship,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<String>> {
    // What no word asked for, no word passed over.
    let (Some(written), Some(test)) = (asked_for.written(), asked_for.expr().row_test().refs())
    else {
        return Ok(None);
    };
    // The end that still has rows is where to read from; the other end is
    // the one whose answer is being explained.  With rows at both ends (two
    // statements that resolved on their own and emptied each other) the
    // child is asked about: "the parent holds N of them".
    let (from, asked) = match (rows(parent, ctx), rows(child, ctx)) {
        (Some(parent_rows), _) if answered_nothing(child, ctx) => (parent_rows, Asked::Child),
        (_, Some(child_rows)) if answered_nothing(parent, ctx) => (child_rows, Asked::Parent),
        _ => return Ok(None),
    };
    let (asked_statement, from_statement) = match asked {
        Asked::Child => (child, parent),
        Asked::Parent => (parent, child),
    };
    let Some(own) = predicate(asked_statement) else {
        return Ok(None);
    };
    // A statement whose own words match nothing anywhere would not have
    // answered under any relationship, and is told so ("matched no
    // symbols").  One row decides it, before reads that enter the reference
    // table by the neighbour: on the kernel `func("typo") { refs "u32" }`
    // spent 160 ms reading what holds and declares `u32`.
    if !cfg.index.has_symbol_matching(&own, &ctx.eph).await? {
        return Ok(None);
    }

    let mut found: Vec<Found> = Vec::new();
    for relation in Relations::ALL.iter() {
        if test.relations().contains(relation) {
            continue;
        }
        let edge = Edge::references(RefTest::relation(relation));
        let instances = related(
            asked,
            asked_statement,
            &from,
            edge,
            vec![own.filter().clone()],
            Drivers::Given {
                by_symbol: from_statement.stands_for_symbols(),
            },
            &ctx.eph,
            cfg,
        )
        .await?;
        let cut = instances.is_cut();
        if instances.is_empty() {
            continue;
        }
        // The read applies what of the predicate its channel carries (types,
        // exact names); the names are those the whole predicate matches.
        let matching = NodePredicate::and(vec![own.filter().clone(), ids_leaf(bound(&instances))]);
        let names = cfg.index.symbol_names_matching(&matching, &ctx.eph).await?;
        if !names.is_empty() {
            found.push(Found {
                relation,
                names,
                at_least: cut,
            });
        }
    }
    if found.is_empty() {
        return Ok(None);
    }

    let parent_words = parent.command().own_words();
    let child_words = child.command().own_words();
    let clauses: Vec<String> = found
        .iter()
        .map(|f| clause(f, asked, parent_words.as_deref(), child_words.as_deref()))
        .collect();
    let one = found.len() == 1 && found[0].names.len() == 1 && !found[0].at_least;
    // What lists them, in place of the statement the word is on (roadmap
    // unit L3: query text that runs where it stands): the statement with the
    // word of each relation passed over, and with no word at all.
    let beside = super::beside_the_word(child);
    let mut rewrites: Vec<String> = found
        .iter()
        .map(
            |f| match super::respelled(Some(words(f.relation).0), &beside) {
                Some(text) => format!("`{text}`"),
                None => format!("`{}` in place of `{written}`", words(f.relation).0),
            },
        )
        .collect();
    let wordless = match super::respelled(None, &beside) {
        Some(text) => format!("`{text}`"),
        None => "no word".to_string(),
    };
    let last = rewrites.pop().unwrap_or_default();
    let mut offers = rewrites;
    offers.push(format!("{last} or {wordless}"));
    Ok(Some(format!(
        "`{written}` lists only {}; {}. {} in its place {} {}",
        what_it_lists(asked_for),
        clauses.join("; "),
        offers.join(", "),
        if one { "lists" } else { "list" },
        if one { "it" } else { "them" },
    )))
}

/// "`field("f")` holds 212 symbols that `func` matches (`⇢`): `a`, `b`, `c`
/// and 209 more", or, asked of the parent, "3 symbols hold `"my_read"`".
fn clause(found: &Found, asked: Asked, parent: Option<&str>, child: Option<&str>) -> String {
    const SHOWN: usize = 3;
    let (_, mark, verbs, verb) = words(found.relation);
    let count = found.names.len();
    let mut listed = found
        .names
        .iter()
        .take(SHOWN)
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ");
    if count > SHOWN {
        if found.at_least {
            listed.push_str(" and more");
        } else {
            listed.push_str(&format!(" and {} more", count - SHOWN));
        }
    }
    let how_many = format!(
        "{}{} symbol{}",
        if found.at_least { "at least " } else { "" },
        count,
        if count == 1 && !found.at_least {
            ""
        } else {
            "s"
        },
    );
    let quoted = |text: &str| format!("`{}`", Diagnostic::quote(text));
    let matching = |text: Option<&str>| match text {
        Some(text) => format!(" that {} matches", quoted(text)),
        None => String::new(),
    };
    match asked {
        Asked::Child => format!(
            "{} {verbs} {how_many}{} (`{mark}`): {listed}",
            parent.map(quoted).unwrap_or_else(|| "it".to_string()),
            matching(child),
        ),
        Asked::Parent => format!(
            "{how_many}{} {} {} (`{mark}`): {listed}",
            matching(parent),
            if count == 1 && !found.at_least {
                verbs
            } else {
                verb
            },
            child.map(quoted).unwrap_or_else(|| "it".to_string()),
        ),
    }
}
