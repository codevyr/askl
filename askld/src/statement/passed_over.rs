//! What a relationship word passed over.
//!
//! **A filter that passed over what it would otherwise have answered says so,
//! once, with a count and the rewrite.**
//!
//! A relationship word selects the edges drawn with its mark, and the four
//! relationships are disjoint: `field("f") refs { func }` does not list what
//! the slot holds.  That is the word doing its job, and it is also the one
//! way an answer comes out empty with nothing wrong in the query.  So where a
//! statement's answer is EMPTY and the word is why, the answer says:
//!
//!  1. `refs` passed over relation rows: "`refs` lists only ordinary
//!     references (`→`); `field("f")` holds 212 symbols …".  The rows named
//!     are the ones a bare `{ }` would have listed there: the statement's own
//!     predicate, related to its neighbour by the relation.
//!  2. `holds` / `declares` was asked of something that cannot be its source:
//!     only a slot holds (a field, or an interface method) and only a macro
//!     declares.
//!
//! A ROLE WORD passes over something else, and says so whether or not the
//! answer is empty: AN UNSTATED ROLE IS UNKNOWN, NEVER "NO".
//!
//!  3. `calls` passed over references that state no role.  One mechanism,
//!     two things to say, per project the edge touched:
//!     - the index of that project states no roles at all (an observation
//!       stored with the project, `Index::what_projects_state`): "the
//!       `linux` index states no roles; `calls` cannot match there".  One
//!       such reference on the edge is enough to say it;
//!     - it does, and some references on this edge still state none:
//!       "`calls` passed over 37 symbols …".  WHY a reference states none
//!       is not said: it differs by language and by indexer (an unexpanded
//!       `#define` body in C, a function variable in Go), and a guess
//!       printed as the reason would be wrong for most of them.
//!       Counted are the symbols that `refs`, written in that one
//!       place, would list and `calls` does not.  They are read from an end
//!       of the edge whose rows the word had no part in choosing
//!       (`rows_not_read_through`), under [`RefTest::UNSTATED`]; less what
//!       the edge itself finds from the same rows; and kept only if the
//!       statement's other edges keep them (`Index::which_relate`).  Only
//!       function, field and data targets: a reference to a type or a
//!       macro has no role to state.
//!  4. Only when the answer is empty and nothing was undecided: nothing
//!     calls `my_read` by name and a slot holds it -- "nothing calls
//!     `my_read` directly; `ops.read` holds it".
//!  5. Only when the answer is empty: a relation word was asked of an index
//!     that has no rows of that relation -- "the `linux` index has no
//!     `declares` rows".
//!
//! A LISTING passes over one thing that is said whatever the word on its
//! edge, a bare scope included:
//!
//!  6. A slot its parent calls through, when what the slot holds is what the
//!     listing asked for: "`func` passed over 3 slots that `"vfs_read"`
//!     calls through …" ([`slots_passed_over`]).  Read only where the index
//!     states roles and has `holds` rows.
//!
//! UNDER AN EXPRESSION (`calls or holds`) each of these is said of the words
//! it is true of, and the expression is quoted as the query wrote it
//! ([`crate::relationship::Relationship`] keeps the words beside the edge):
//!
//!  - 1 is said when `refs` is among the words and some relation is not:
//!    "`has or refs` lists only containment (`▸`) and ordinary references
//!    (`→`); …".
//!  - 3 is said when a role word is among them and `refs` is not (beside
//!    `refs` a reference that states nothing is admitted, and nothing was
//!    passed over).  The EXPRESSION passed the symbols over; what is not
//!    known is the role ("whether it calls them"); and what cannot match on
//!    an index that states no roles is the role word, not `holds` beside it.
//!  - 4 is not said to an expression that asked for `holds`: the slot was
//!    not passed over.
//!  - 2 and 5 are said of each relation word among them, whatever stands
//!    beside it: a word that could not match is one reason fewer for the
//!    answer to be empty, and the reader is owed it.
//!
//! Worked out once per edge, after the statements have run.  The reads are
//! the derive's own (`find_child_instance_ids` / `find_parent_instance_ids`)
//! under the passed-over test, so they are bounded as it is (`read_cap + 1`
//! rows, a budget of references, "at least" when cut) and answered from the
//! SQL cache as it is: a repeated query says what the first one said.
//!
//! For the empty-answer notices the neighbour's rows are taken from where
//! they still are: its final selection, or what its probe resolved before
//! the narrowing emptied it (`ExecutionContext::probe_resolved`).  Nothing
//! is read for them unless an answer came out empty: not cut (that answer is
//! said to be incomplete), and not empty because its own words match nothing
//! anywhere (that one is told so).
//!
//! The role notice is the one that reads on a query whose answer is fine.
//! It costs one small read of what the projects state (cached), the rows of
//! one end by id, and one bounded read; a second and a third only when the
//! first found something to count.

use std::collections::{BTreeMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use index::db_diesel::{
    AskSide, CompositeFilter, DefaultSymbolTypeMixin, EphContext, NodePredicate, Operand,
    ProjectStates, Set, SymbolInstanceIdMixin, SymbolTypeMixin, Traversal, TraversalMode, Whole,
    SYMBOL_TYPE_DATA, SYMBOL_TYPE_FIELD, SYMBOL_TYPE_FUNCTION, SYMBOL_TYPE_MACRO,
};
use index::edge::{Edge, RefTest, Relations};
use index::roles::{Relation, Roles};
use index::symbols::SymbolInstanceId;

use super::Statement;
use crate::cfg::ControlFlowGraph;
use crate::diagnostic::Diagnostic;
use crate::execution_context::{statement_key, ExecutionContext};
use crate::hierarchy::Hierarchy;
use crate::relationship::{self, Relationship, Word};

/// The word, the mark and the verb form of a relation.
fn words(relation: Relation) -> (&'static str, &'static str, &'static str, &'static str) {
    match relation {
        // (word, mark, "X <verbs> them", "they <verb> X")
        Relation::Declares => ("declares", "↦", "declares", "declare"),
        Relation::Holds => ("holds", "⇢", "holds", "hold"),
    }
}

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

/// The rows a statement can still be asked about: what it ended as, or, when
/// narrowing emptied it, what its probe had resolved before.
fn rows(statement: &Rc<Statement>, ctx: &ExecutionContext) -> Option<Operand<SymbolInstanceId>> {
    if let Some(selection) = statement.get_selection(ctx) {
        if !selection.is_empty() {
            return Some(selection.instance_ids());
        }
    }
    ctx.probe_resolved
        .get(&statement_key(statement))
        .filter(|ids| !ids.is_empty())
        .cloned()
        .map(Operand::Whole)
}

/// The ids of `rows` a notice binds, whatever its mode.
///
/// A notice explains an answer from the rows its statements have, cut or
/// not, and says "at least" where a read it made was cut; a cut statement's
/// rows are bound as they are.  Every read of this module binds rows of a
/// mode only known at run time through here.
fn bound(rows: &Operand<SymbolInstanceId>) -> &[SymbolInstanceId] {
    match rows {
        Operand::Whole(rows) => rows.ids(),
        Operand::Cut(rows) => rows.legacy_cut_ids(),
    }
}

/// The statement's answer is empty, and is all of what it means.
///
/// A cut selection is a subset, empty or not, and its statement is already
/// said to be incomplete: nothing here explains it.  It is also the
/// expensive case -- on the kernel `mod("amdgpu") refs { func }` leaves
/// `func` cut and empty, and reading what 931 module instances declare and
/// hold added 100 ms to a 250 ms query to say nothing.
fn answered_nothing(statement: &Rc<Statement>, ctx: &ExecutionContext) -> bool {
    statement
        .get_selection(ctx)
        .is_none_or(|selection| selection.is_empty() && !selection.cut())
}

/// The statement names nothing itself and lists what its neighbour relates
/// to.  A listing leaves folded symbols out; a statement that names a symbol
/// shows it folded or not.
fn is_listing(statement: &Rc<Statement>) -> bool {
    statement
        .command()
        .selectors()
        .all(|s| s.is_non_constraining_selector())
}

/// What the statement itself asks for, as these notices name it
/// ([`crate::statement::StatementPredicate::for_notice`]).
fn predicate(statement: &Rc<Statement>) -> Option<NodePredicate> {
    statement.predicate().for_notice().cloned()
}

/// One relation a `refs` passed over, as found.
struct Found {
    relation: Relation,
    names: Vec<String>,
    at_least: bool,
}

/// Which end of the edge answered nothing, and so is the one asked about.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    Child,
    Parent,
}

pub(super) async fn notices(
    statements: &[Rc<Statement>],
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> Vec<Diagnostic> {
    let mut said: Vec<Diagnostic> = Vec::new();
    // Once: an index that states no roles is one fact, however many scopes
    // carry the word that ran into it.
    let mut messages: HashSet<String> = HashSet::new();
    // What the projects state, once it has been asked for (notice 6 asks at
    // every listing under an edge that admits a call).
    let mut states: Option<Vec<ProjectStates>> = None;
    for child in statements {
        let Some(parent) = child.parent().and_then(|p| p.upgrade()) else {
            continue;
        };
        // The edge, and the words of the query that asked for it.  A scope
        // that wrote none (the bare `{ }`) passed over nothing.
        let asked = child.relationship();
        // Containment is not a row of the reference table.
        let Some(test) = asked.expr().row_test().refs() else {
            continue;
        };
        // A call through a slot is an ordinary reference that states a call:
        // every edge that admits one may have had a slot at its end.  This
        // one is about the listing, and is said at it.
        if test.admits(Roles::CALL.bits(), 0) {
            match slots_passed_over(child, &parent, &mut states, ctx, cfg).await {
                Ok(Some(message)) => {
                    if messages.insert(message.clone()) {
                        said.push(Diagnostic::passed_over(
                            child.command().query_statement_span().clone(),
                            message,
                        ));
                    }
                }
                Ok(None) => {}
                Err(e) => tracing::debug!("the slots a listing passed over: {}", e),
            }
        }
        let empty = answered_nothing(child, ctx) || answered_nothing(&parent, ctx);
        // A role word, and no `refs` beside it to admit what states nothing.
        let narrowed_to_roles = !test.any_ordinary() && test.roles().bits() != 0;
        let relation_words = relation_words(asked);

        let mut notices: Vec<anyhow::Result<Option<String>>> = Vec::new();
        if narrowed_to_roles {
            // By default, empty or not: what the word could not decide.
            let undecided = unstated_roles(child, &parent, asked, ctx, cfg).await;
            // Every reference here states what it does: then an empty answer
            // is a fact, and the one thing left to say is where the target
            // went.  (Undecided, "nothing calls it" is not known.)  An
            // expression that asked for what a slot holds was not one hop
            // short: it passed no slot over.
            let decided = matches!(&undecided, Ok(none) if none.is_empty());
            match undecided {
                Ok(undecided) => notices.extend(undecided.into_iter().map(|m| Ok(Some(m)))),
                Err(e) => notices.push(Err(e)),
            }
            if decided && !test.relations().contains(Relation::Holds) {
                notices.push(held_by_a_slot(child, &parent, asked, ctx, cfg).await);
            }
        }
        if empty && test.any_ordinary() {
            notices.push(passed_over_relations(child, &parent, asked, ctx, cfg).await);
        }
        if empty && !relation_words.is_empty() {
            let wrong_kind = not_a_source(&parent, &relation_words, ctx, cfg).await;
            // The source could be one: then whether the index records the
            // relation at all is the next thing an empty answer may be about.
            let could_be_a_source = matches!(&wrong_kind, Ok(None));
            notices.push(wrong_kind);
            if could_be_a_source {
                notices.push(no_such_rows(child, &parent, &relation_words, ctx, cfg).await);
            }
        }
        for notice in notices {
            match notice {
                Ok(Some(message)) => {
                    if messages.insert(message.clone()) {
                        said.push(Diagnostic::passed_over(
                            parent.command().query_statement_span().clone(),
                            message,
                        ));
                    }
                }
                Ok(None) => {}
                Err(e) => tracing::debug!("what a relationship word passed over: {}", e),
            }
        }
    }
    said
}

/// The relation words of an expression, in the order written, with the
/// relation each asks for.
fn relation_words(asked: &Relationship) -> Vec<(Word, Relation)> {
    asked
        .words()
        .iter()
        .filter_map(|word| word.relation().map(|relation| (*word, relation)))
        .collect()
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

/// The derive's own read (`Selector::derive_from_parent`,
/// `Command::notify_from_selection`), under `edge` instead of the edge the
/// query wrote: the rows of the asked statement that `from` relates to.  A
/// listing passes over folded symbols there, so it does here, and what it
/// would not have listed is not counted.  `parts` are the terms of the
/// asked statement's predicate the read conjoins.
async fn related(
    asked: Asked,
    asked_statement: &Rc<Statement>,
    from: &Operand<SymbolInstanceId>,
    edge: Edge,
    parts: Vec<CompositeFilter>,
    eph: &EphContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Operand<SymbolInstanceId>> {
    let mode = asked_statement.traversal_mode();
    let lists = is_listing(asked_statement) && mode != TraversalMode::Unnest;
    let filter = NodePredicate::and(parts);
    match asked {
        Asked::Child => {
            let traversal = match lists {
                true => Traversal::default()
                    .direct_only(mode)
                    .outer_parent(bound(from)),
                false => Traversal::default(),
            };
            cfg.index
                .find_child_instance_ids(from, edge, &traversal, &filter, None, eph)
                .await
        }
        Asked::Parent => {
            let traversal = match lists {
                true => Traversal::default().innermost_only(mode),
                false => Traversal::default(),
            };
            cfg.index
                .find_parent_instance_ids(from, edge, &traversal, &filter, None, eph)
                .await
        }
    }
}

fn ids_leaf(ids: &[SymbolInstanceId]) -> CompositeFilter {
    CompositeFilter::leaf(SymbolInstanceIdMixin::new(ids))
}

/// Notice 1: the relation rows an edge that asked for `refs` passed over.
async fn passed_over_relations(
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
    let asked_statement = match asked {
        Asked::Child => child,
        Asked::Parent => parent,
    };
    let Some(own) = predicate(asked_statement) else {
        return Ok(None);
    };
    // A statement whose own words match nothing anywhere would not have
    // answered under any relationship, and is told so ("matched no
    // symbols").  One row decides it, before reads that enter the reference
    // table by the neighbour: on the kernel `func("typo") refs { "u32" }`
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
    let rewrites: Vec<String> = found
        .iter()
        .map(|f| format!("`{} {{ … }}`", words(f.relation).0))
        .collect();
    Ok(Some(format!(
        "`{written}` lists only {}; {}. {} or `{{ … }}` {} {}",
        what_it_lists(asked_for),
        clauses.join("; "),
        rewrites.join(", "),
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

/// Notice 2: a relation word asked of rows none of which can be its source.
async fn not_a_source(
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

/// How an expression that names a role word reads in a sentence.
struct RoleWords {
    /// The whole expression as written: `calls or holds`.  It is the
    /// expression that passed something over.
    expression: String,
    /// Its role words as written: `calls`, `writes or reads`.  What a
    /// reference that states nothing leaves unknown is the role.
    roles: String,
    /// The same after "they": `call`, `write or read`.
    they: String,
}

fn role_words(asked: &Relationship) -> RoleWords {
    let roles: Vec<&Word> = asked
        .words()
        .iter()
        .filter(|word| word.role().is_some())
        .collect();
    RoleWords {
        expression: asked.written().unwrap_or_default(),
        roles: relationship::join(roles.iter().map(|word| word.text())),
        they: relationship::join(roles.iter().map(|word| word.they())),
    }
}

/// The rows a statement has whatever the edge to `across` asks: what its
/// probe resolved without being bound by that neighbour
/// (`ExecutionContext::probe_through`).
///
/// Where to read from when asking what the word on that edge passed over.
/// What the statement ended as will not do, and neither will rows a probe
/// read through that edge: both already lack the rows whose only references
/// the word passed over, and those are the rows being asked about.
fn rows_not_read_through(
    statement: &Rc<Statement>,
    across: &Rc<Statement>,
    ctx: &ExecutionContext,
) -> Option<Set<SymbolInstanceId, Whole>> {
    let key = statement_key(statement);
    let bound_by = ctx.probe_through.get(&key)?;
    if bound_by.contains(&statement_key(across)) {
        return None;
    }
    ctx.probe_resolved
        .get(&key)
        .filter(|ids| !ids.is_empty())
        .cloned()
}

/// The rows of a neighbour that a candidate can be tested against: what its
/// probe resolved without being bound by the statement asked about, or what
/// it ended as when that is all of what it means.
fn settled_rows(
    statement: &Rc<Statement>,
    asked_statement: &Rc<Statement>,
    ctx: &ExecutionContext,
) -> Option<Set<SymbolInstanceId, Whole>> {
    rows_not_read_through(statement, asked_statement, ctx).or_else(|| {
        statement
            .get_selection(ctx)
            .filter(|selection| !selection.is_empty())
            .and_then(|selection| selection.instance_ids().into_whole())
    })
}

/// A reference to one of these can state a role.  A reference to a type or
/// to a macro cannot: nothing is omitted when it states none.
const CAN_STATE_A_ROLE: [i32; 3] = [SYMBOL_TYPE_FUNCTION, SYMBOL_TYPE_FIELD, SYMBOL_TYPE_DATA];

/// Notice 3: what a role word could not decide, per project the edge touched.
async fn unstated_roles(
    child: &Rc<Statement>,
    parent: &Rc<Statement>,
    asked_for: &Relationship,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Vec<String>> {
    // Read from an end whose rows do not depend on the word, and ask about
    // the other: what the parent's rows name (the targets passed over), or
    // what names the child's rows (the sources).  One sentence per edge.
    // An end that wrote no words of its own is the one the word fills in, so
    // it is asked about first (`calls { "hook" }` lists callers); between two
    // that wrote some, the targets first.  The other end is asked about only
    // when nothing was passed over at the first (`func calls { "hook" }`:
    // `hook` was found, and a function that only names it was not).
    let targets = (rows_not_read_through(parent, child, ctx), Asked::Child);
    let sources = (rows_not_read_through(child, parent, ctx), Asked::Parent);
    let directions = if parent.command().own_words().is_none() {
        [sources, targets]
    } else {
        [targets, sources]
    };
    for (from, asked) in directions {
        let Some(from) = from else {
            continue;
        };
        let said = undecided_from(child, parent, asked_for, from, asked, ctx, cfg).await?;
        if !said.is_empty() {
            return Ok(said);
        }
    }
    Ok(vec![])
}

/// [`unstated_roles`] read from one end: `from` are that end's rows, `asked`
/// the other end.
async fn undecided_from(
    child: &Rc<Statement>,
    parent: &Rc<Statement>,
    asked_for: &Relationship,
    from: Set<SymbolInstanceId, Whole>,
    asked: Asked,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Vec<String>> {
    let asked_statement = match asked {
        Asked::Child => child,
        Asked::Parent => parent,
    };
    let Some(own) = predicate(asked_statement) else {
        return Ok(vec![]);
    };
    // See `passed_over_relations`: a statement whose own words match nothing
    // anywhere would not have answered under any word.
    if !cfg.index.has_symbol_matching(&own, &ctx.eph).await? {
        return Ok(vec![]);
    }

    // The rows to read from, by project: what an index states is a fact
    // about one upload.
    let states = cfg.index.what_projects_state().await?;
    let mut by_project: BTreeMap<String, (ProjectStates, Vec<(SymbolInstanceId, i32)>)> =
        BTreeMap::new();
    for row in cfg
        .index
        .instances_matching(&NodePredicate::new(ids_leaf(from.ids())), &ctx.eph)
        .await?
    {
        let Some(state) = states.iter().find(|s| s.project == row.project) else {
            continue;
        };
        by_project
            .entry(state.name.clone())
            .or_insert_with(|| (state.clone(), Vec::new()))
            .1
            .push((row.instance_id(), row.symbol_type));
    }

    let words = role_words(asked_for);
    let unstated = Edge::references(RefTest::UNSTATED);
    let mut said = Vec::new();
    for (project, (state, rows)) in by_project {
        if !state.states_roles {
            // Nothing in this index states a role, so the word cannot match
            // there whatever the code does.  One row is enough to know the
            // word ran into it.
            // The rows of a whole set that are in this project: all of them.
            let from =
                Operand::as_given(rows.iter().map(|(instance, _)| *instance).collect(), false);
            let mut one = ctx.eph.clone();
            one.set_read_cap(1);
            let instances = related(
                asked,
                asked_statement,
                &from,
                unstated,
                vec![own.filter().clone()],
                &one,
                cfg,
            )
            .await?;
            // A read that ran past its budget of references returns none of
            // them and says so: there were more than enough.
            if !instances.is_empty() || instances.is_cut() {
                said.push(format!(
                    "the `{project}` index states no roles; `{}` cannot match there. \
                     `refs {{ … }}` lists its references",
                    words.roles
                ));
            }
            continue;
        }

        // The target of a reference is the child's row: only a target that
        // can be called, written or taken is counted.
        let mut parts = vec![own.filter().clone()];
        let from: Vec<SymbolInstanceId> = match asked {
            Asked::Child => {
                parts.push(CompositeFilter::leaf(DefaultSymbolTypeMixin::new(
                    CAN_STATE_A_ROLE.to_vec(),
                )));
                rows.iter().map(|(instance, _)| *instance).collect()
            }
            Asked::Parent => rows
                .iter()
                .filter(|(_, symbol_type)| CAN_STATE_A_ROLE.contains(symbol_type))
                .map(|(instance, _)| *instance)
                .collect(),
        };
        if from.is_empty() {
            continue;
        }
        // As above: this project's rows of a whole set.
        let from = Operand::as_given(from, false);
        let instances = related(
            asked,
            asked_statement,
            &from,
            unstated,
            parts.clone(),
            &ctx.eph,
            cfg,
        )
        .await?;
        let cut = instances.is_cut();
        if instances.is_empty() {
            if cut {
                // More unstated references than the read's budget: none came
                // back, so there is nothing to count or to name -- and
                // saying nothing would pass them over in silence.
                said.push(uncounted(
                    &words,
                    asked,
                    parent.command().own_words().as_deref(),
                    child.command().own_words().as_deref(),
                ));
            }
            continue;
        }
        // Less the rows the scope's own edge finds from the same end: a
        // symbol that another reference states the role to (or that the
        // edge reaches some other way it asks for) was found, not passed
        // over.  (Not "less what the answer shows": a statement somebody
        // named shows its rows whether or not the word found them.)
        let found = related(
            asked,
            asked_statement,
            &from,
            child.edge_expr().row_test(),
            parts.clone(),
            &ctx.eph,
            cfg,
        )
        .await?;
        if found.is_cut() {
            // Which rows the word found is not all known, so which it passed
            // over is not either: no count would be true.  (The statement
            // asked about is then cut as well, and says it is incomplete.)
            continue;
        }
        let found: HashSet<i64> = cfg
            .index
            .instances_matching(&NodePredicate::new(ids_leaf(bound(&found))), &ctx.eph)
            .await?
            .into_iter()
            .map(|row| row.symbol)
            .collect();
        // The read applies what of the predicate its channel carries; the
        // rows are those the whole predicate matches.
        let matching = NodePredicate::and(vec![own.filter().clone(), ids_leaf(bound(&instances))]);
        let candidates: Vec<_> = cfg
            .index
            .instances_matching(&matching, &ctx.eph)
            .await?
            .into_iter()
            .filter(|row| !found.contains(&row.symbol))
            .collect();
        if candidates.is_empty() {
            continue;
        }
        // "Passed over" means `refs` in this one place would have listed
        // them: the statement's other edges must keep them too.
        // Of the rows the unstated read found, in its mode.
        let candidate_rows = Operand::as_given(
            candidates.iter().map(|row| row.instance_id()).collect(),
            instances.is_cut(),
        );
        let Some(kept) =
            kept_by_other_edges(asked_statement, child, asked, candidate_rows, ctx, cfg).await?
        else {
            continue;
        };
        let kept: HashSet<SymbolInstanceId> = kept.iter().collect();
        let names: std::collections::BTreeSet<String> = candidates
            .into_iter()
            .filter(|row| kept.contains(&row.instance_id()))
            .map(|row| row.name)
            .collect();
        if names.is_empty() {
            continue;
        }
        said.push(undecided(
            &words,
            asked,
            &names.into_iter().collect::<Vec<_>>(),
            cut,
            parent.command().own_words().as_deref(),
            child.command().own_words().as_deref(),
        ));
    }
    Ok(said)
}

/// Which of `candidates` -- rows the asked statement would gain with `refs`
/// on the edge to `child` -- its OTHER edges would keep.  `None` when a
/// neighbour has no settled rows to test against, or the test could not be
/// read to its end: then nothing can be said.
async fn kept_by_other_edges(
    asked_statement: &Rc<Statement>,
    child: &Rc<Statement>,
    asked: Asked,
    mut candidates: Operand<SymbolInstanceId>,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<Operand<SymbolInstanceId>>> {
    // (neighbour, the edge between them, the side the CANDIDATES are on)
    let mut others: Vec<(Rc<Statement>, Edge, AskSide)> = Vec::new();
    if asked == Asked::Parent {
        if let Some(above) = asked_statement.parent().and_then(|p| p.upgrade()) {
            others.push((
                above,
                asked_statement.edge_expr().row_test(),
                AskSide::Children,
            ));
        }
    }
    for below in asked_statement.children() {
        if asked == Asked::Parent && statement_key(&below) == statement_key(child) {
            continue; // the edge being asked about
        }
        let edge = below.edge_expr().row_test();
        others.push((below, edge, AskSide::Parents));
    }
    for (neighbour, edge, side) in others {
        if candidates.is_empty() {
            break;
        }
        let Some(theirs) = settled_rows(&neighbour, asked_statement, ctx) else {
            return Ok(None);
        };
        let theirs = Operand::Whole(theirs);
        let related = match side {
            AskSide::Parents => {
                cfg.index
                    .which_relate(&candidates, &theirs, AskSide::Parents, edge, &ctx.eph)
                    .await?
            }
            AskSide::Children => {
                cfg.index
                    .which_relate(&theirs, &candidates, AskSide::Children, edge, &ctx.eph)
                    .await?
            }
        };
        if !related.whole {
            return Ok(None);
        }
        // Those of the candidates that relate, in the candidates' mode.
        candidates = Operand::as_given(related.ids, candidates.is_cut());
    }
    Ok(Some(candidates))
}

/// The same, when the references were too many to read: "`calls` passed over
/// more references than could be read here, which `mod("x")` makes without
/// stating a role …".
fn uncounted(words: &RoleWords, asked: Asked, parent: Option<&str>, child: Option<&str>) -> String {
    let quoted = |text: &str| format!("`{}`", Diagnostic::quote(text));
    let (expression, roles) = (&words.expression, &words.roles);
    let why = "without stating a role";
    let whose = match asked {
        Asked::Child => format!(
            "which {} makes",
            parent.map(quoted).unwrap_or_else(|| "it".to_string())
        ),
        Asked::Parent => format!(
            "made to {}",
            child.map(quoted).unwrap_or_else(|| "it".to_string())
        ),
    };
    format!(
        "`{expression}` passed over more references than could be read here, {whose} {why}. \
         Whether they are what `{roles}` asks for is not known; `refs {{ … }}` lists them"
    )
}

/// "`calls` passed over 2 symbols that `"caller"` names without stating a
/// role: `maybe`, `plain`. Whether it calls
/// them is not known; `refs { … }` lists them".
fn undecided(
    words: &RoleWords,
    asked: Asked,
    names: &[String],
    at_least: bool,
    parent: Option<&str>,
    child: Option<&str>,
) -> String {
    const SHOWN: usize = 3;
    let count = names.len();
    let one = count == 1 && !at_least;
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
    let how_many = format!(
        "{}{} symbol{}",
        if at_least { "at least " } else { "" },
        count,
        if one { "" } else { "s" },
    );
    let quoted = |text: &str| format!("`{}`", Diagnostic::quote(text));
    let matching = |text: Option<&str>| match text {
        Some(text) => format!(" matching {}", quoted(text)),
        None => String::new(),
    };
    let why = "without stating a role";
    let (expression, roles, they) = (&words.expression, &words.roles, &words.they);
    let (them, lists) = if one {
        ("it", "lists it")
    } else {
        ("them", "lists them")
    };
    match asked {
        Asked::Child => {
            let source = parent.map(quoted).unwrap_or_else(|| "it".to_string());
            format!(
                "`{expression}` passed over {how_many}{} that {source} names {why}: {listed}. \
                 Whether it {roles} {them} is not known; `refs {{ … }}` {lists}",
                matching(child),
            )
        }
        Asked::Parent => {
            let target = child.map(quoted).unwrap_or_else(|| "it".to_string());
            format!(
                "`{expression}` passed over {how_many}{} that {} {target} {why}: {listed}. \
                 Whether {} {target} is not known; `refs {{ … }}` {lists}",
                matching(parent),
                if one { "names" } else { "name" },
                if one {
                    format!("it {roles}")
                } else {
                    format!("they {they}")
                },
            )
        }
    }
}

/// Notice 4: a role word found nothing, every reference to the target states
/// what it does, and a slot holds the target.
///
/// `calls` is literal: a call through `ops->read(...)` is a call of the slot.
/// So "who calls `my_read`" is empty for every function that is only ever
/// stored in a table, which is most of a kernel.  The answer is right and the
/// question was one hop short; it says where the hop is.
async fn held_by_a_slot(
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
            Edge::references(RefTest::relation(Relation::Holds)),
            &Traversal::default(),
            &NodePredicate::and(vec![]),
            None,
            &ctx.eph,
        )
        .await?;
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
         `{}{} {{ field holds {{ {target} }} }}` goes through the slot",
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

/// What only a source of `relation` can be, for "records what a … …".
fn recorded_by(relation: Relation) -> &'static str {
    match relation {
        Relation::Declares => "what a macro declares",
        Relation::Holds => "what a slot holds",
    }
}

/// Notice 5: a relation word found nothing in an index that has no rows of
/// that relation.
///
/// Said of the projects the edge's rows are in, and only when the answer is
/// empty.  Whether such rows "would have been in the answer" cannot be asked
/// of rows that do not exist; what can be said is that this index was never
/// going to answer.
async fn no_such_rows(
    child: &Rc<Statement>,
    parent: &Rc<Statement>,
    relation_words: &[(Word, Relation)],
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<String>> {
    // An end that answered nothing because its own words match nothing
    // anywhere is told that, and the index is not why.
    for statement in [child, parent] {
        if !answered_nothing(statement, ctx) || is_listing(statement) {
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

/// Notice 6: a listing left out a slot its parent calls through, and what the
/// slot holds is what the listing asked for.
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
///  - it is a LISTING (it names nothing itself) with a filter, and its
///    answer is not cut (a cut answer is already said to be incomplete);
///  - the edge from its parent admits a call (the caller checks: a bare
///    scope, `refs`, `calls`, an expression with one of them);
///  - the parent's rows are in a project whose index states roles and has
///    `holds` rows.  Elsewhere no reference is a known call or nothing is
///    recorded behind a slot, and NOTHING IS READ: on such an index the
///    notice costs one look at what the projects state, once per query (and
///    that one is answered from the SQL cache where there is one);
///  - the parent refers, STATING A CALL, to fields the listing's own
///    predicate does not match (a slot it lists was not passed over);
///  - those fields hold rows the predicate does match, which the edge does
///    not find by itself (a function called by name as well is listed
///    already) and which the statements in the listing's braces would keep
///    ([`kept_below`]).
///
/// So it is said exactly when the query it offers, with the hop written
/// (`"vfs_read" calls { field holds { func } }`), lists something this
/// answer lacks.  A called field that holds nothing is not counted: there is
/// nothing to follow.  Neither is a field the parent only names: a
/// reference that states no role is not a known call.
///
/// Counted and named are the slots (distinct names, as the other notices
/// name symbols: three, then "and N more"); "at least" where a read was cut.
async fn slots_passed_over(
    child: &Rc<Statement>,
    parent: &Rc<Statement>,
    states: &mut Option<Vec<ProjectStates>>,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<String>> {
    if !is_listing(child) {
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
            &Traversal::default(),
            &NodePredicate::leaf(DefaultSymbolTypeMixin::new(vec![SYMBOL_TYPE_FIELD])),
            None,
            &ctx.eph,
        )
        .await?;
    if called.is_empty() {
        return Ok(None);
    }
    let called_cut = called.is_cut();
    // ... that the listing left out.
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

    // What they hold that the listing asked for: the derive's own read, as
    // `field holds { … }` would make it.
    let holds = Edge::references(RefTest::relation(Relation::Holds));
    let held = related(
        Asked::Child,
        child,
        &slot_rows,
        holds,
        vec![own.filter().clone()],
        &ctx.eph,
        cfg,
    )
    .await?;
    if held.is_empty() {
        return Ok(None);
    }
    let held_cut = held.is_cut();
    // Less what the edge finds from the parent itself.
    let found = related(
        Asked::Child,
        child,
        &callers,
        child.edge_expr().row_test(),
        vec![own.filter().clone()],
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
        .which_relate(&slot_rows, &behind, AskSide::Parents, holds, &ctx.eph)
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
    // The listing as the query wrote it.  (One that wrote nothing at all, a
    // bare `{ }` under a carried filter, has the braces it stands in for a
    // span, and is quoted as the nothing it wrote.)
    let wrote_nothing = child.command().own_words().is_none() && child.children().next().is_none();
    let listing = if wrote_nothing {
        String::new()
    } else {
        child.command().span().as_str().to_string()
    };
    Ok(Some(slots_message(
        &names.into_iter().collect::<Vec<_>>(),
        at_least,
        parent.command().own_words().as_deref(),
        child.command().own_words().as_deref(),
        &listing,
    )))
}

/// Which of `rows` -- rows `statement` would have -- the statements in its
/// braces would keep, and whether that is only some of them (a read was cut;
/// every row returned is true).  `None` when it cannot be decided.
///
/// Only a strong statement narrows.  One that resolved on its own (its probe was not bound by
/// `statement`) is asked as it stands.  One that takes its rows from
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
            // A weak statement narrows nobody (`weakness`): it only lists
            // what its neighbour leads to, and so does everything past it.
            if below.get_state().weak {
                continue;
            }
            let edge = below.edge_expr().row_test();
            let theirs = match rows_not_read_through(&below, statement, ctx) {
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
                .which_relate(&rows, &theirs, AskSide::Parents, edge, &ctx.eph)
                .await?;
            subset |= !related.whole;
            // Those of the rows that relate, in the rows' mode.
            rows = Operand::as_given(related.ids, rows.is_cut());
        }
        Ok(Some((rows, subset)))
    })
}

/// "`func` passed over 3 slots that `"vfs_read"` calls through: `a`, `b`,
/// `c`; follow them: `"vfs_read" calls { field holds { func } }`".
///
/// What it offers is the parent's own words, the hop, and the listing as the
/// query wrote it, braces and all: a query that runs.  Two things it cannot
/// spell that way are left as the shape to fill in: a parent that wrote no
/// words of its own, or whose words stand around a relationship word (the
/// statement would then say its relationship twice), and a listing too long
/// to quote.
fn slots_message(
    names: &[String],
    at_least: bool,
    parent: Option<&str>,
    child: Option<&str>,
    listing: &str,
) -> String {
    const SHOWN: usize = 3;
    // A listing is quoted whole up to this many characters.
    const WHOLE: usize = 60;
    let count = names.len();
    let one = count == 1 && !at_least;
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
    let how_many = format!(
        "{}{} slot{}",
        if at_least { "at least " } else { "" },
        count,
        if one { "" } else { "s" },
    );
    let quoted = |text: &str| format!("`{}`", Diagnostic::quote(text));
    let filter = child
        .map(quoted)
        .unwrap_or_else(|| "the filter carried into this scope".to_string());
    let caller = parent
        .map(quoted)
        .unwrap_or_else(|| "the statement above".to_string());
    let one_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let listing = one_line(listing);
    let inner = if listing.chars().count() <= WHOLE {
        listing
    } else {
        format!("{} {{ … }}", child.map(one_line).unwrap_or_default())
    };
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
        "" => "{ }".to_string(),
        inner => format!("{{ {inner} }}"),
    };
    format!(
        "{filter} passed over {how_many} that {caller} calls through: {listed}; follow {}: \
         `{source}calls {{ field holds {held} }}`",
        if one { "it" } else { "them" },
    )
}
