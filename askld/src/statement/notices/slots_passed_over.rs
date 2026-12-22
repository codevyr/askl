//! Notice 6: an optional statement left out a slot its parent calls through,
//! and what the slot holds is what the optional statement asked for.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use index::db_diesel::{
    AskSide, BySymbol, ChildKeeps, CompositeFilter, DefaultSymbolTypeMixin, Drivers,
    MatchedInstance, NodePredicate, Operand, ProjectStates, SymbolTypeMixin, Traversal,
    SYMBOL_TYPE_FIELD,
};
use index::edge::{Edge, RefTest};
use index::roles::{Relation, Roles};
use index::symbols::SymbolInstanceId;

use super::{
    bound, ids_leaf, names_nothing, predicate, related, rows, rows_not_read_through,
    rows_read_from_below, way_to, Asked,
};
use crate::cfg::ControlFlowGraph;
use crate::diagnostic::{counted, Diagnostic};
use crate::execution_context::ExecutionContext;
use crate::hierarchy::Hierarchy;
use crate::relationship::Word;
use crate::statement::{ChildKind, Role, Statement};

/// Notice 6: an optional statement left out a slot its parent calls through,
/// and what the slot holds is what the optional statement asked for.
///
/// `calls` IS LITERAL: `ops->read(...)` is a call of the slot, a field.  So
/// `"vfs_read" { func { func } }` loses the hop without a word: the field is
/// not a function, and the functions it dispatches to are one relationship
/// further, behind `holds`.  Any filter leaves things out and that is its
/// job; this is said because what stands behind the slot is what the filter
/// ASKED for.
///
/// It is said of a statement, once, when all of these hold:
///
///  - it is a OPTIONAL (it names nothing itself) with a filter, and its
///    answer is not cut (a cut answer is already said to be incomplete);
///  - the edge from its parent admits a call (the caller checks: a bare
///    scope, `refs`, `calls`, an expression with one of them);
///  - the parent's rows are in a project whose index states roles and has
///    `holds` rows.  Elsewhere no reference is a known call or nothing is
///    recorded behind a slot, and NOTHING IS READ: on such an index the
///    notice costs one look at what the projects state, once per query (and
///    that one is answered from the SQL cache where there is one);
///  - the parent refers, STATING A CALL, to fields the optional statement's own
///    predicate does not match (a slot it lists was not passed over);
///  - those fields hold rows the predicate does match, which the edge does not
///    find by itself (a function called by name as well is listed already) and
///    which the statements in the optional statement's braces would keep
///    ([`kept_below`]).
///
/// So it is said exactly when the query it offers, with the hop written
/// (`"vfs_read" { calls field { holds func } }`), lists something this
/// answer lacks -- where what the slots hold was read whole.
///
/// A CUT SAMPLE IS NOT CHECKED FURTHER (unit N3, the owner's decision of
/// 2026-12-05).  Where the read of what the slots hold comes back cut and
/// there are statements below to check it against, the notice is said at
/// once of the slots holding what that read returned, with "at least" and
/// the words that what they hold was not checked against the statements
/// below.  It then claims no more than it read: the parent calls through
/// those slots, the statement's words passed them over, and they hold more
/// of what it asked for than one read takes.  Whether following them lists
/// anything this answer lacks is not known, and the rewrite is offered, not
/// promised.  Checking a cut sample would walk the statements below from a
/// truncated set of rows, at a read of the read cap per level (on the
/// kernel about 130 ms a level), and its verdict would still be about that
/// subset only.
///
/// A called field that holds nothing is not counted: there is nothing to
/// follow.  Neither is a field the parent only names: a reference that
/// states no role is not a known call.
///
/// Counted and named are the slots (distinct names, as the other notices
/// name symbols: three, then "and N more"); "at least" where a read was cut.
pub(super) async fn slots_passed_over(
    child: &Rc<Statement>,
    parent: &Rc<Statement>,
    states: &mut Option<Vec<ProjectStates>>,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<String>> {
    if !names_nothing(child) {
        return Ok(None);
    }
    // No filter, nothing left out.
    let Some(own) = child.predicate().filters_for_notice().cloned() else {
        return Ok(None);
    };
    if child
        .get_selection(ctx)
        .is_some_and(|selection| selection.cut())
    {
        return Ok(None);
    }
    // AN INDEX THAT STATES NO ROLES HAS NO KNOWN CALL, and one without
    // `holds` rows has nothing behind a slot.  Decided before any row is
    // read.
    let follows = |state: &ProjectStates| state.states_roles && state.has_holds;
    let states: &[ProjectStates] = match states {
        Some(states) => states,
        None => states.insert(cfg.index.what_projects_state().await?),
    };
    if !states.iter().any(follows) {
        return Ok(None);
    }
    let Some(parent_rows) = rows(parent, ctx) else {
        return Ok(None);
    };
    let callers: Vec<SymbolInstanceId> = cfg
        .index
        .instances_matching(&NodePredicate::new(ids_leaf(bound(&parent_rows))), &ctx.eph)
        .await?
        .into_iter()
        .filter(|row| {
            states
                .iter()
                .any(|state| state.project == row.project && follows(state))
        })
        .map(|row| row.instance_id())
        .collect();
    if callers.is_empty() {
        return Ok(None);
    }
    // The parent's rows in the projects that follow, in the parent's mode.
    let callers = Operand::as_given(callers, parent_rows.is_cut());

    // The fields the parent calls through ...
    let call = RefTest::stating(Roles::CALL).expect("a role is asked for");
    let called = cfg
        .index
        .find_child_instance_ids(
            &callers,
            Edge::references(call),
            &Traversal::default().into(),
            &NodePredicate::leaf(DefaultSymbolTypeMixin::new(vec![SYMBOL_TYPE_FIELD])),
            ChildKeeps::Witnesses,
            Drivers::Given {
                by_symbol: parent.stands_for_symbols(),
            },
            None,
            &ctx.eph,
        )
        .await?
        .ids;
    if called.is_empty() {
        return Ok(None);
    }
    let called_cut = called.is_cut();
    // ... that the optional statement left out.
    let slots = cfg
        .index
        .instances_matching(
            &NodePredicate::and(vec![
                ids_leaf(bound(&called)),
                CompositeFilter::leaf(SymbolTypeMixin::new(SYMBOL_TYPE_FIELD)),
                CompositeFilter::not(own.filter().clone()),
            ]),
            &ctx.eph,
        )
        .await?;
    if slots.is_empty() {
        return Ok(None);
    }
    // Of the fields called, in that read's mode.
    let slot_rows = Operand::as_given(
        slots.iter().map(|row| row.instance_id()).collect(),
        called_cut,
    );

    // What they hold that the optional statement asked for: the derive's own
    // read, as `field { holds … }` would make it.
    let holds = Edge::references(RefTest::relation(Relation::Holds));
    let held = related(
        Asked::Child,
        child,
        &slot_rows,
        holds,
        vec![own.filter().clone()],
        Drivers::Given { by_symbol: false },
        &ctx.eph,
        cfg,
    )
    .await?;
    if held.is_empty() {
        return Ok(None);
    }
    let held_cut = held.is_cut();
    // A CUT SAMPLE IS NOT CHECKED FURTHER (unit N3): neither against what
    // the edge finds by itself nor down the statements below.
    if held_cut && checks_below(child) {
        return unchecked(child, parent, &slots, &slot_rows, &held, &own, ctx, cfg).await;
    }
    // Less what the edge finds from the parent itself.
    let found = related(
        Asked::Child,
        child,
        &callers,
        child.edge_expr().row_test(),
        vec![own.filter().clone()],
        Drivers::Things {
            by_symbol: parent.stands_for_symbols(),
        },
        &ctx.eph,
        cfg,
    )
    .await?;
    if found.is_cut() {
        return Ok(None);
    }
    let found: HashSet<i64> = cfg
        .index
        .instances_matching(&NodePredicate::new(ids_leaf(bound(&found))), &ctx.eph)
        .await?
        .into_iter()
        .map(|row| row.symbol)
        .collect();
    // The read applies what of the predicate its channel carries; the rows
    // are those the whole predicate matches.
    let behind: Vec<SymbolInstanceId> = cfg
        .index
        .instances_matching(
            &NodePredicate::and(vec![own.filter().clone(), ids_leaf(bound(&held))]),
            &ctx.eph,
        )
        .await?
        .into_iter()
        .filter(|row| !found.contains(&row.symbol))
        .map(|row| row.instance_id())
        .collect();
    // Of what the slots hold, in that read's mode.
    let behind = Operand::as_given(behind, held_cut);
    let Some((behind, subset)) = kept_below(child, behind, ctx, cfg).await? else {
        return Ok(None);
    };
    if behind.is_empty() {
        return Ok(None);
    }
    // The slots that hold one of them.
    let holding = cfg
        .index
        .which_relate(
            &slot_rows,
            &behind,
            AskSide::Parents,
            BySymbol {
                parents: false,
                children: child.stands_for_symbols(),
            },
            holds,
            way_to(child),
            &ctx.eph,
        )
        .await?;
    let names: std::collections::BTreeSet<String> = slots
        .into_iter()
        .filter(|row| holding.ids.contains(&row.instance_id()))
        .map(|row| row.name)
        .collect();
    if names.is_empty() {
        return Ok(None);
    }
    let parent_cut = parent
        .get_selection(ctx)
        .is_some_and(|selection| selection.cut());
    let at_least = called_cut || held_cut || subset || !holding.whole || parent_cut;
    Ok(Some(said(
        child,
        parent,
        names,
        Checked::Below { at_least },
    )))
}

/// Whether there is anything below `statement` to check what a slot holds
/// against: a statement in its braces that narrows ([`kept_below`] walks
/// those, and passes over an optional one).
fn checks_below(statement: &Rc<Statement>) -> bool {
    statement
        .children()
        .any(|below| below.get_state().role != Role::Optional)
}

/// The notice where what the slots hold came back cut (`held`, read at the
/// read cap): said at once, of the slots holding the rows it returned that
/// the statement's whole predicate matches, and not checked against the
/// statements below.  One read for the predicate's terms the derive's
/// channel does not carry; one more, which slot holds which, only where the
/// slots passed over have more than one name.
#[allow(clippy::too_many_arguments)]
async fn unchecked(
    child: &Rc<Statement>,
    parent: &Rc<Statement>,
    slots: &[MatchedInstance],
    slot_rows: &Operand<SymbolInstanceId>,
    held: &Operand<SymbolInstanceId>,
    own: &NodePredicate,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<String>> {
    let matching: Vec<SymbolInstanceId> = cfg
        .index
        .instances_matching(
            &NodePredicate::and(vec![own.filter().clone(), ids_leaf(bound(held))]),
            &ctx.eph,
        )
        .await?
        .into_iter()
        .map(|row| row.instance_id())
        .collect();
    if matching.is_empty() {
        return Ok(None);
    }
    let mut names: std::collections::BTreeSet<String> =
        slots.iter().map(|row| row.name.clone()).collect();
    if names.len() > 1 {
        let matching = Operand::as_given(matching, true);
        let holds = Edge::references(RefTest::relation(Relation::Holds));
        let holding = cfg
            .index
            .which_relate(
                slot_rows,
                &matching,
                AskSide::Parents,
                BySymbol {
                    parents: false,
                    children: child.stands_for_symbols(),
                },
                holds,
                way_to(child),
                &ctx.eph,
            )
            .await?;
        names = slots
            .iter()
            .filter(|row| holding.ids.contains(&row.instance_id()))
            .map(|row| row.name.clone())
            .collect();
        if names.is_empty() {
            return Ok(None);
        }
    }
    Ok(Some(said(child, parent, names, Checked::NotBelow)))
}

/// Whether what the slots hold was checked against the statements below.
#[derive(Clone, Copy)]
enum Checked {
    /// It was; "at least" where a read was cut.
    Below { at_least: bool },
    /// It was not: what they hold came back cut (unit N3).  Always "at
    /// least".
    NotBelow,
}

/// The notice, for the slots `names`.
fn said(
    child: &Rc<Statement>,
    parent: &Rc<Statement>,
    names: std::collections::BTreeSet<String>,
    checked: Checked,
) -> String {
    // The optional statement as the query wrote it, less its own relationship
    // word: the hop offered says how it is reached.  (One that wrote nothing at
    // all, a bare `{ }` under a filter a `context` line holds, has the braces
    // it stands in for a span, and is quoted as the nothing it wrote.)
    let wrote_nothing = child.command().own_words().is_none() && child.children().next().is_none();
    let written = if wrote_nothing {
        String::new()
    } else {
        without_own_word(child)
    };
    // A statement written with `some` has the word in front of it (the
    // parser refuses it anywhere else).  The hop stands in place of the
    // statement, so the word stands in front of each statement of the hop
    // (`slots_message`), and not inside it, where it would be refused.
    let some = matches!(child.kind(), ChildKind::Some);
    let written = if some {
        without_some(&written)
    } else {
        written
    };
    slots_message(
        &names.into_iter().collect::<Vec<_>>(),
        checked,
        parent.command().own_words().as_deref(),
        child.command().own_words().as_deref(),
        &written,
        some,
        &context_lines_in_the_braces(child, parent),
    )
}

/// Which of `rows` -- rows `statement` would have -- the statements in its
/// braces would keep, and whether that is only some of them (a read was cut;
/// every row returned is true).  `None` when it cannot be decided.
///
/// Only a statement in the core narrows.  One whose rows are a fact not read
/// through the edge to `statement` (`rows_not_read_through`) is asked as it
/// stands, and so is one whose survivors below
/// it a compiled read already found (unit N2, `rows_read_from_below`).  One
/// that takes its rows from
/// `statement` has, in what it ended as, only what `statement`'s rows led
/// to, and `rows` are not among those: it is derived from `rows` here, by
/// the derive's own read, and asked about its own braces in turn.
fn kept_below<'a>(
    statement: &'a Rc<Statement>,
    mut rows: Operand<SymbolInstanceId>,
    ctx: &'a ExecutionContext,
    cfg: &'a ControlFlowGraph,
) -> Pin<Box<dyn Future<Output = anyhow::Result<Option<(Operand<SymbolInstanceId>, bool)>>> + 'a>> {
    Box::pin(async move {
        let mut subset = false;
        for below in statement.children() {
            if rows.is_empty() {
                break;
            }
            // An optional statement narrows nobody (`core`): it only lists
            // what its neighbour leads to, and so does everything past it.
            if below.get_state().role == Role::Optional {
                continue;
            }
            let edge = below.edge_expr().row_test();
            let theirs = match rows_not_read_through(&below, statement, ctx)
                .or_else(|| rows_read_from_below(&below, ctx))
            {
                Some(theirs) => Operand::Whole(theirs),
                None => {
                    let Some(own) = predicate(&below) else {
                        return Ok(None);
                    };
                    let instances = related(
                        Asked::Child,
                        &below,
                        &rows,
                        edge,
                        vec![own.filter().clone()],
                        Drivers::Given {
                            by_symbol: statement.stands_for_symbols(),
                        },
                        &ctx.eph,
                        cfg,
                    )
                    .await?;
                    subset |= instances.is_cut();
                    let matching: Vec<SymbolInstanceId> = if instances.is_empty() {
                        vec![]
                    } else {
                        cfg.index
                            .instances_matching(
                                &NodePredicate::and(vec![
                                    own.filter().clone(),
                                    ids_leaf(bound(&instances)),
                                ]),
                                &ctx.eph,
                            )
                            .await?
                            .into_iter()
                            .map(|row| row.instance_id())
                            .collect()
                    };
                    // Of what the derive found, in its mode.
                    let matching = Operand::as_given(matching, instances.is_cut());
                    let Some((kept, some)) = kept_below(&below, matching, ctx, cfg).await? else {
                        return Ok(None);
                    };
                    subset |= some;
                    kept
                }
            };
            let related = cfg
                .index
                .which_relate(
                    &rows,
                    &theirs,
                    AskSide::Parents,
                    BySymbol {
                        parents: statement.stands_for_symbols(),
                        children: below.stands_for_symbols(),
                    },
                    edge,
                    way_to(&below),
                    &ctx.eph,
                )
                .await?;
            subset |= !related.whole;
            // Those of the rows that relate, in the rows' mode.
            rows = Operand::as_given(related.ids, rows.is_cut());
        }
        Ok(Some((rows, subset)))
    })
}

/// The text of a statement written with `some`, less the word: it is the
/// statement's first (`crate::statement::parse` refuses `some` anywhere
/// else).
fn without_some(written: &str) -> String {
    let text = written.trim_start();
    match text.strip_prefix("some") {
        Some(rest) if !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_') => {
            rest.trim_start().to_string()
        }
        _ => text.to_string(),
    }
}

/// The text of `statement` as written, less the relationship word it wrote
/// for itself (a word a `context` line holds for it stands elsewhere).
fn without_own_word(statement: &Statement) -> String {
    let span = statement.command().span();
    let text = span.as_str();
    match statement.context().relationship().setting() {
        Some(word) if word.place().start() >= span.start() && word.place().end() <= span.end() => {
            let (start, end) = (
                word.place().start() - span.start(),
                word.place().end() - span.start(),
            );
            format!("{} {}", &text[..start], &text[end..])
        }
        _ => text.to_string(),
    }
}

/// The words of the `context` lines written in `parent`'s braces, where the
/// optional statement stands, as one line (`context func hide("x"); `), or
/// nothing.
///
/// The query the notice offers replaces those braces, and what they hold for
/// the optional statement must hold for the hop as well: `func "via" { context
/// func }` is offered `func "via" { context func; calls field { holds } }`, not
/// a hop that lists what the slot holds of every type.  They are the entries of
/// the optional statement's record written inside its parent's words: the lines
/// of blocks farther out stand outside them and stay where the user wrote them.
fn context_lines_in_the_braces(child: &Statement, parent: &Statement) -> String {
    let braces = parent.command().span();
    let record = child.context();
    let mut places: Vec<&crate::span::Span> = record
        .predicate()
        .iter()
        .map(|term| term.setting().place())
        .chain(record.line_relationship().map(|setting| setting.place()))
        .chain(record.hiding().iter().map(|setting| setting.place()))
        .chain(record.limits().iter().map(|setting| setting.place()))
        .chain(record.nesting().map(|setting| setting.place()))
        .filter(|place| place.start() >= braces.start() && place.end() <= braces.end())
        .collect();
    places.sort_by_key(|place| place.start());
    places.dedup_by_key(|place| place.start());
    if places.is_empty() {
        return String::new();
    }
    let words: Vec<&str> = places.iter().map(|place| place.as_str().trim()).collect();
    format!("context {}; ", words.join(" "))
}

/// "`func` passed over 3 slots that `"vfs_read"` calls through: `a`, `b`,
/// `c`; follow them: `"vfs_read" { calls field { holds func } }`".
///
/// Not checked below (unit N3): "`func` passed over at least 1 slot that
/// `"vfs_read"` calls through: `file_operations.read`; what it holds was not
/// checked against the statements below, there is too much to check. To
/// follow it: `…`" -- an offer, since where it leads was not checked.  Its
/// singular and plural go by the count ("at least 1 slot").
///
/// What it offers is the parent's own words, the hop, and the optional
/// statement as the query wrote it, braces and all: a query that runs.  A
/// statement written with `some` (`some`: its text came without the word)
/// has the word in front of each statement of the hop, `{ some calls field
/// { some holds func } }`: the parent is still kept only if what the
/// statement asked for is found, now through the slot.  A parent
/// that wrote no words of its own, or whose words stand around a relationship
/// word (the statement would then say its relationship twice), is left out of
/// it.  An optional statement too long to quote, or written on several lines
/// (joining its lines would join its statements), is not quoted at all: the
/// message says where the hop goes in words, and offers no shortened query that
/// would not parse (roadmap unit L3).
fn slots_message(
    names: &[String],
    checked: Checked,
    parent: Option<&str>,
    child: Option<&str>,
    written: &str,
    some: bool,
    lines: &str,
) -> String {
    const SHOWN: usize = 3;
    // An optional statement is quoted whole up to this many characters.
    const WHOLE: usize = 60;
    let count = names.len();
    let (at_least, one) = match checked {
        Checked::Below { at_least } => (at_least, count == 1 && !at_least),
        Checked::NotBelow => (true, count == 1),
    };
    let them = if one { "it" } else { "them" };
    // What comes between the slots listed and the way to follow them, and
    // what stands before a way written out in words.
    let (follow, before_words) = match checked {
        Checked::Below { .. } => (format!("; follow {them}"), ":"),
        Checked::NotBelow => (
            format!(
                "; what {} not checked against the statements below, there is too much to \
                 check. To follow {them}",
                if one { "it holds was" } else { "they hold was" },
            ),
            ",",
        ),
    };
    let mut listed = names
        .iter()
        .take(SHOWN)
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ");
    if count > SHOWN {
        if at_least {
            listed.push_str(" and more");
        } else {
            listed.push_str(&format!(" and {} more", count - SHOWN));
        }
    }
    let how_many = counted(count, at_least, "slot", "slots");
    let quoted = |text: &str| format!("`{}`", Diagnostic::quote(text));
    let filter = child
        .map(quoted)
        .unwrap_or_else(|| "the tests a `context` line holds here".to_string());
    // The word in front of each statement of the hop.
    let some = if some { "some " } else { "" };
    let caller = parent
        .map(quoted)
        .unwrap_or_else(|| "the statement above".to_string());
    let one_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    // Measured as the query wrote the statement, its `some` and all.
    let as_written = format!("{some}{}", written.trim());
    let quotable = !as_written.contains('\n') && as_written.chars().count() <= WHOLE;
    if !quotable {
        return format!(
            "{filter} passed over {how_many} that {caller} calls through: {listed}{follow}{before_words} \
             write `{some}calls field` in place of this statement, and this statement, with `holds`{}, \
             in its braces",
            if some.is_empty() { "" } else { " after its `some`" },
        );
    }
    let inner = one_line(written);
    let says_a_relationship = |words: &str| {
        words
            .split_whitespace()
            .any(|token| Word::named(token.trim_matches(|c| c == '(' || c == ')')).is_some())
    };
    let source = match parent {
        Some(words) if !says_a_relationship(words) => format!("{} ", one_line(words)),
        _ => String::new(),
    };
    let held = match inner.trim() {
        "" => format!("{some}holds"),
        inner => format!("{some}holds {inner}"),
    };
    format!(
        "{filter} passed over {how_many} that {caller} calls through: {listed}{follow}: \
         `{source}{{ {lines}{some}calls field {{ {held} }} }}`",
    )
}
