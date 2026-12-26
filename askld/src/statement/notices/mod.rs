//! What a relationship word passed over.
//!
//! **A filter that passed over what it would otherwise have answered says so,
//! once, with a count and the rewrite.**
//!
//! A relationship word selects the edges drawn with its mark, and the four
//! relationships are disjoint: `field("f") { refs func }` does not list what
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
//!       (`rows_not_read_through`, or a read of it by itself from a
//!       neighbour, `unstated_roles::rows_to_read_from`), under
//!       [`RefTest::UNSTATED`]; less what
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
//! AN OPTIONAL STATEMENT passes over one thing that is said whatever the word
//! on its edge, a bare scope included:
//!
//!  6. A slot its parent calls through, when what the slot holds is what the
//!     optional statement asked for: "`func` passed over 3 slots that
//!     `"vfs_read"` calls through …" ([`slots_passed_over`]).  Read only where
//!     the index states roles and has `holds` rows.  Where what the slot
//!     holds comes back cut, it is said at once, "at least", with the words
//!     that what it holds was not checked against the statements below
//!     (unit N3).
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
//! the narrowing emptied it (`ProbeFacts::resolved`).  Nothing
//! is read for them unless an answer came out empty: not cut (that answer is
//! said to be incomplete), and not empty because its own words match nothing
//! anywhere (that one is told so).
//!
//! HIDING says why as well (`hiding`, roadmap unit L2e): 7. an answer
//! hiding emptied names the hiding and offers `unhide`; 8. an `unhide` that
//! reaches nothing says so; 9. a `hide` on a statement that cannot matter
//! there offers the `context` form; 10. a general child that lists what a
//! named sibling hides below says so.  They are worked out by
//! [`hiding_notices`], before the no-match suggestions, which a statement
//! hiding emptied does not get: every spelling would be hidden as well.
//!
//! The role notice is the one that reads on a query whose answer is fine.
//! It costs one small read of what the projects state (cached), the rows of
//! one end by id, and one bounded read; a second and a third only when the
//! first found something to count.

use std::collections::HashSet;
use std::rc::Rc;

use index::db_diesel::{
    CompositeFilter, Drivers, EphContext, NodePredicate, Operand, ProjectStates, Set,
    SymbolInstanceIdMixin, Traversal, TraversalMode, Way, Whole,
};
use index::roles::{Relation, Roles};
use index::symbols::SymbolInstanceId;

use super::staged::StagedHow;
use super::{Role, Statement};
use crate::cfg::ControlFlowGraph;
use crate::diagnostic::Diagnostic;
use crate::execution_context::{statement_key, ExecutionContext};
use crate::hierarchy::Hierarchy;
use crate::relationship::{self, Relationship, Word};

mod held_by_a_slot;
mod hiding;
mod no_such_rows;
mod not_a_source;
pub(crate) mod not_asked;
pub(crate) mod not_tested;
mod passed_over_relations;
mod slots_passed_over;
mod unstated_roles;

use self::held_by_a_slot::held_by_a_slot;
use self::no_such_rows::no_such_rows;
use self::not_a_source::not_a_source;
use self::passed_over_relations::passed_over_relations;
use self::slots_passed_over::slots_passed_over;
use self::unstated_roles::{decided_false, empty_and, pair_undecided, unstated_roles};

pub use self::not_asked::{LOOKED_FOR_A_BODY, NOT_ASKED_READS, NOT_ASKED_REFERENCES};

/// The word, the mark and the verb form of a relation.
fn words(relation: Relation) -> (&'static str, &'static str, &'static str, &'static str) {
    match relation {
        // (word, mark, "X <verbs> them", "they <verb> X")
        Relation::Declares => ("declares", "↦", "declares", "declare"),
        Relation::Holds => ("holds", "⇢", "holds", "hold"),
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
    ctx.probes
        .resolved(statement_key(statement))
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
/// expensive case -- on the kernel `mod("amdgpu") { refs func }` leaves
/// `func` cut and empty, and reading what 931 module instances declare and
/// hold added 100 ms to a 250 ms query to say nothing.
fn answered_nothing(statement: &Rc<Statement>, ctx: &ExecutionContext) -> bool {
    statement
        .get_selection(ctx)
        .is_none_or(|selection| selection.is_empty() && !selection.cut())
}

/// The statement's words name nothing ([`Statement::names_a_start`]): it was
/// derived from what its neighbour relates to, whatever its role.  What is
/// derived leaves folded symbols out; a statement that names a symbol shows
/// it folded or not.
fn names_nothing(statement: &Rc<Statement>) -> bool {
    !statement.names_a_start()
}

/// WHICH WAY THE LINE BETWEEN `child` AND ITS PARENT IS FOLLOWED (unit BE;
/// `DECISIONS.md` §4j): it SELECTS the parent when the child is required
/// (a named child, `some`), or when the child is optional and was found
/// from a statement in its own braces, so that the parent is found through
/// it (both statements above the name in `{ { "kfree" } }`: the optional
/// statements are read from the core outward); it LISTS the child from its
/// parent otherwise.  A notice that asks which rows relate along the line
/// ([`index::db_diesel::Index::which_relate`]) asks it the way the
/// statements' own reads do: where the line selects its parent, only from
/// a parent's instance that has a body.
fn way_to(child: &Statement) -> Way {
    fn reaches_the_core(statement: &Statement) -> bool {
        statement.get_state().role != Role::Optional
            || statement.children().any(|below| reaches_the_core(&below))
    }
    if reaches_the_core(child) {
        Way::SelectsParent
    } else {
        Way::ListsChild
    }
}

/// WHETHER A NOTICE MAY SPEAK OF `statement` (unit NO2): not when it is
/// written with `no` or lies in the braces of one.  What is said of a
/// statement under `no`, and what a notice offers in its place, is unit
/// NO3's (its texts are the owner's): a sentence written for a statement
/// that shows its rows, or an offer that copies its words into a positive
/// rewrite, says something else under `no` (`"p" { calls field { holds no
/// func } }` is not what "follow the slots" means).  The one condition every
/// producer of a notice about a statement asks: of its subject, and, for a
/// line, of the child that writes it.  Said of the statements beside or
/// above a `no` statement, a notice stays.
pub(crate) fn spoken_of(statement: &Statement) -> bool {
    !statement.is_under_no()
}

/// WHETHER A NOTICE OF WHAT A LINE DID NOT ASK OF ITS PARENT MAY READ THE
/// LINE TO `child` (unit NO3): where it may speak of the child, and on the
/// line of a `no` statement to a parent it may speak of.  What such a line
/// did not ask is said of the parent, whose answer it is
/// ([`not_asked`]); nothing is said of the `no` statement.
pub(crate) fn line_spoken_of(child: &Statement) -> bool {
    spoken_of(child)
        || (matches!(child.kind(), crate::statement::ChildKind::No)
            && child
                .parent()
                .and_then(|p| p.upgrade())
                .is_some_and(|p| spoken_of(&p)))
}

/// What the statement itself asks for, as these notices name it
/// ([`crate::statement::StatementPredicate::for_notice`]).
fn predicate(statement: &Rc<Statement>) -> Option<NodePredicate> {
    statement.predicate().for_notice().cloned()
}

/// THE LINE TO `child` DECIDED ON THE PAIR (units PA2, TT1): its
/// expression's normal form, for a group expression (`calls and writes`,
/// `refs and not calls`) and a two-table one (`has and not refs`, a bare
/// `not calls`); `None` for a row test.
pub(crate) fn pair_expression(child: &Statement) -> Option<index::edge::EdgeNf> {
    child
        .edge_expr()
        .pair()
        .map(|pair| pair.normal_form().clone())
}

/// Whether the edge between `child` and its parent carries a role word and
/// no `refs` beside it to admit what states nothing: where notice 3
/// ([`unstated_roles`]) is worked out, empty answer or not, reading the
/// facts of the statements around it (`rows_not_read_through`).
pub(crate) fn edge_is_narrowed_to_roles(child: &Statement) -> bool {
    child
        .relationship()
        .expr()
        .row_test()
        .refs()
        .is_some_and(|test| !test.any_ordinary() && test.roles().bits() != 0)
}

/// Which end of the edge answered nothing, and so is the one asked about.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    Child,
    Parent,
}

/// What a relationship word passed over: the notices, and the lines a
/// notice was said of (or could not be decided for), by the identity of the
/// line's child: an optional statement read along one of those is not also
/// said to have found nothing that relates (unit N5): the notice says why.
pub(super) struct EdgeNotices {
    pub said: Vec<Diagnostic>,
    pub edges: HashSet<usize>,
    /// The lines, by the identity of the line's child, a notice gave the
    /// reason of an empty answer for: a pair expression false of every pair
    /// or an `and` no pair satisfies.  The plain "none of them relate" note
    /// of such a line gives way to the reason (the owner, 2026-12-25,
    /// "Reason only"; `compiled::CompiledCore::plain_note`).
    pub reasoned: HashSet<usize>,
}

pub(super) async fn notices(
    statements: &[Rc<Statement>],
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> EdgeNotices {
    let mut said: Vec<Diagnostic> = Vec::new();
    let mut edges: HashSet<usize> = HashSet::new();
    let mut reasoned: HashSet<usize> = HashSet::new();
    // Once: an index that states no roles is one fact, however many scopes
    // carry the word that ran into it.
    let mut messages: HashSet<String> = HashSet::new();
    // What the projects state, once it has been asked for (notice 6 asks at
    // every optional statement under an edge that admits a call).
    let mut states: Option<Vec<ProjectStates>> = None;
    for child in statements.iter().filter(|s| spoken_of(s)) {
        let Some(parent) = child.parent().and_then(|p| p.upgrade()) else {
            continue;
        };
        // The edge, and the words of the query that asked for it.  A scope
        // that wrote none (the bare `{ }`) passed over nothing.
        let asked = child.relationship();
        // A LINE DECIDED ON THE PAIR (unit PA2): what its pairs left
        // undecided, and an empty `and`; the notices of a row test's words
        // read the line by one row and are not said of it.
        if let Some(nf) = pair_expression(child) {
            // Each with whether it is the reason of an empty answer.
            let mut notices: Vec<(bool, anyhow::Result<Option<String>>)> = Vec::new();
            match pair_undecided(child, &parent, asked, &nf, ctx, cfg).await {
                Ok(undecided) => {
                    notices.extend(undecided.into_iter().map(|m| (false, Ok(Some(m)))))
                }
                Err(e) => notices.push((false, Err(e))),
            }
            if answered_nothing(child, ctx) {
                // Every pair decided: the expression is false of them.
                let decided = notices.is_empty();
                notices.push((true, empty_and(child, &parent, asked, ctx, cfg).await));
                if decided {
                    notices.push((true, decided_false(child, &parent, asked, ctx, cfg).await));
                }
            }
            for (reason, notice) in notices {
                match notice {
                    Ok(Some(message)) => {
                        edges.insert(statement_key(child));
                        if reason {
                            reasoned.insert(statement_key(child));
                        }
                        if messages.insert(message.clone()) {
                            said.push(Diagnostic::passed_over(
                                parent.command().place().clone(),
                                message,
                            ));
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        edges.insert(statement_key(child));
                        tracing::debug!("what a pair expression left undecided: {}", e)
                    }
                }
            }
            continue;
        }
        // Containment is not a row of the reference table.
        let Some(test) = asked.expr().row_test().refs() else {
            continue;
        };
        // A call through a slot is an ordinary reference that states a call:
        // every edge that admits one may have had a slot at its end.  This
        // one is about the optional statement, and is said at it.
        if test.admits(Roles::CALL.bits(), 0) {
            match slots_passed_over(child, &parent, &mut states, ctx, cfg).await {
                Ok(Some(message)) => {
                    edges.insert(statement_key(child));
                    if messages.insert(message.clone()) {
                        said.push(Diagnostic::passed_over(
                            child.command().place().clone(),
                            message,
                        ));
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    edges.insert(statement_key(child));
                    tracing::debug!("the slots an optional statement passed over: {}", e)
                }
            }
        }
        let empty = answered_nothing(child, ctx) || answered_nothing(&parent, ctx);
        let narrowed_to_roles = edge_is_narrowed_to_roles(child);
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
                    edges.insert(statement_key(child));
                    if messages.insert(message.clone()) {
                        said.push(Diagnostic::passed_over(
                            parent.command().place().clone(),
                            message,
                        ));
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    edges.insert(statement_key(child));
                    tracing::debug!("what a relationship word passed over: {}", e)
                }
            }
        }
    }
    // WHAT A STATEMENT'S LINES DID NOT ASK OF IT (unit BN, [`not_asked`]),
    // at its words: the lines it was said of are said of.
    for parent in statements.iter().filter(|s| spoken_of(s)) {
        // Issued for the statement they are about, as the compiled core
        // issues its own check of it (`not_asked::only_declared`).
        let issuer = index::db_diesel::sql_trace::Issuer {
            statement: Some(statement_key(parent)),
            step: index::db_diesel::sql_trace::Step::Notices,
        };
        let said_of =
            index::db_diesel::sql_trace::issued_for(issuer, not_asked::said(parent, ctx, cfg));
        match said_of.await {
            Ok(sentences) => {
                if !sentences.is_empty() {
                    edges.extend(
                        parent
                            .children()
                            .filter(|child| {
                                way_to(child) == Way::SelectsParent && line_spoken_of(child)
                            })
                            .map(|child| statement_key(&child)),
                    );
                    // What was not asked is why it is empty: an optional
                    // statement is not also said to have found nothing.
                    if answered_nothing(parent, ctx) {
                        edges.insert(statement_key(parent));
                    }
                }
                for message in sentences {
                    if messages.insert(message.clone()) {
                        said.push(Diagnostic::passed_over(
                            parent.command().place().clone(),
                            message,
                        ));
                    }
                }
            }
            Err(e) => {
                edges.extend(
                    parent
                        .children()
                        .filter(|child| {
                            way_to(child) == Way::SelectsParent && line_spoken_of(child)
                        })
                        .map(|child| statement_key(&child)),
                );
                tracing::debug!("what a line did not ask: {}", e)
            }
        }
    }
    // WHAT `no` DID NOT TEST (unit NO3, [`not_tested`]), at the `no`
    // statements' words.
    let not_tested = not_tested::said(statements, ctx, cfg).await;
    said.extend(not_tested.said);
    edges.extend(not_tested.explained);
    EdgeNotices {
        said,
        edges,
        reasoned,
    }
}

/// What the hiding notices say ([`hiding`]), and the statements whose empty
/// answer the hiding explains: a no-match warning inside one of those
/// (`(start, end)` of its words) is not given suggestions, which would be
/// spellings that find nothing either.
pub(super) struct HidingNotices {
    pub said: Vec<Diagnostic>,
    pub emptied: Vec<(usize, usize)>,
    /// The statements whose empty answer hiding may explain and the notice
    /// could not tell (its read failed), by `(start, end)` of their words:
    /// nothing else is said of them as if hiding were not why (unit N5).
    pub undecided: Vec<(usize, usize)>,
}

pub(super) async fn hiding_notices(
    statements: &[Rc<Statement>],
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> HidingNotices {
    let mut said: Vec<Diagnostic> = Vec::new();
    let mut emptied: Vec<(usize, usize)> = Vec::new();
    let mut undecided: Vec<(usize, usize)> = Vec::new();
    let mut messages: HashSet<String> = HashSet::new();
    let mut say = |said: &mut Vec<Diagnostic>, span: crate::span::Span, message: String| {
        if messages.insert(message.clone()) {
            said.push(Diagnostic::passed_over(span, message));
        }
    };
    let spoken: Vec<Rc<Statement>> = statements
        .iter()
        .filter(|s| spoken_of(s))
        .cloned()
        .collect();
    for (span, message) in hiding::unhides_that_reach_nothing(&spoken) {
        say(&mut said, span, message);
    }
    for statement in &spoken {
        let at = statement.command().place().clone();
        match hiding::emptied_by_hiding(statement, ctx, cfg).await {
            Ok(Some(message)) => {
                let words = statement.command().place();
                emptied.push((words.start(), words.end()));
                say(&mut said, at.clone(), message);
            }
            Ok(None) => {}
            Err(e) => {
                let words = statement.command().place();
                undecided.push((words.start(), words.end()));
                tracing::debug!("what hiding emptied: {}", e)
            }
        }
        match hiding::hide_that_cannot_matter(statement, ctx, cfg).await {
            Ok(Some(message)) => say(&mut said, at.clone(), message),
            Ok(None) => {}
            Err(e) => tracing::debug!("a hide that cannot matter: {}", e),
        }
        if let Some(message) = hiding::listed_by_a_general_sibling(statement, ctx) {
            say(&mut said, statement.command().span().clone(), message);
        }
    }
    HidingNotices {
        said,
        emptied,
        undecided,
    }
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

/// The derive read (`find_child_instance_ids`, as an optional statement is
/// read from its parent, `super::optional`), under `edge` instead of the
/// edge the query wrote: the rows of the asked statement that `from` relates to.  An
/// optional statement passes over folded symbols there, so it does here, and
/// what it would not have listed is not counted.  `parts` are the terms of the
/// asked statement's predicate the read conjoins.
///
/// `drivers` is what a row of `from` stands for (unit F2).  Its
/// `by_symbol` (unit M2): the statement `from` is the rows of says
/// `symbol`, so each row stands for every instance of its symbol, as in the
/// statement's own derive, children or parents; false for rows that are no
/// statement's (the fields a slot notice reads).  A notice names what it
/// read: [`Drivers::Given`], the rows as the statement kept them, a lower
/// bound of what their things lead to, not whole where a kept row's thing
/// has a place not kept (a container's, a marked symbol's), so that what it
/// says is "at least".  A read whose rows are TAKEN AWAY from what a notice
/// names ("less what the edge finds by itself") stands for the statement's
/// own answer, and a lower bound there would make the notice claim too
/// much: [`Drivers::Things`], as the statement's own derive reads.  The
/// parents of given rows are read from the children's things either way.
///
/// The rows come back cut when the read was cut or not every instance read (unit D1):
/// a notice takes either as a lower bound and says "at least", as before.
#[allow(clippy::too_many_arguments)]
async fn related(
    asked: Asked,
    asked_statement: &Rc<Statement>,
    from: &Operand<SymbolInstanceId>,
    edge: impl Into<index::db_diesel::DeriveLine>,
    parts: Vec<CompositeFilter>,
    drivers: Drivers,
    eph: &EphContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Operand<SymbolInstanceId>> {
    related_within(
        asked,
        asked_statement,
        from,
        edge,
        parts,
        drivers,
        None,
        eph,
        cfg,
    )
    .await
}

/// [`related`], within `within` where the asked statement's rows are known
/// whole (its probe resolved it): a line decided on the pair is then read
/// by the symbols of those rows (the placement law: a whole statement is
/// passed as what it is), never as all the other end relates to.
#[allow(clippy::too_many_arguments)]
async fn related_within(
    asked: Asked,
    asked_statement: &Rc<Statement>,
    from: &Operand<SymbolInstanceId>,
    edge: impl Into<index::db_diesel::DeriveLine>,
    parts: Vec<CompositeFilter>,
    drivers: Drivers,
    within: Option<&Set<SymbolInstanceId, Whole>>,
    eph: &EphContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Operand<SymbolInstanceId>> {
    let edge: index::db_diesel::DeriveLine = edge.into();
    let mode = asked_statement.listing_mode();
    let lists = names_nothing(asked_statement) && mode != TraversalMode::Unnest;
    let filter = NodePredicate::and(parts);
    match asked {
        Asked::Child => {
            let traversal = match lists {
                true => Traversal::default()
                    .direct_only(mode)
                    .outer_parent(bound(from)),
                false => Traversal::default().into(),
            };
            cfg.index
                .find_child_instance_ids(
                    from,
                    edge.clone(),
                    &traversal,
                    &filter,
                    super::optional::child_keeps(asked_statement),
                    drivers,
                    within,
                    eph,
                )
                .await
                .map(|derived| derived.ids)
        }
        Asked::Parent => {
            let traversal = match lists {
                true => Traversal::default().innermost_only(mode),
                false => Traversal::default(),
            };
            cfg.index
                .find_parent_instance_ids(
                    from,
                    drivers.by_symbol(),
                    asked_statement.stands_for_symbols(),
                    edge,
                    &traversal,
                    &filter,
                    within,
                    eph,
                )
                .await
                .map(|derived| derived.ids)
        }
    }
}

fn ids_leaf(ids: &[SymbolInstanceId]) -> CompositeFilter {
    CompositeFilter::leaf(SymbolInstanceIdMixin::new(ids))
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

/// The rows a statement has whatever the edge to `across` asks, when a read
/// already made gave them whole: a FACT about the statement that does not
/// depend on that edge.
///
/// Where to read from when asking what the word on that edge passed over.
/// What the statement ended as will not do in general: a statement of a
/// core is read through every line of its core, so it already lacks the
/// rows whose only references the word passed over, and those are the rows
/// being asked about.  The facts, in order:
///
/// - its wave-0 probe resolved it, whole and not empty: read on its own
///   words, bound by no neighbour;
/// - it is optional and its own read ([`super::optional`]) is whole, not
///   empty, and `across` is not the neighbour it was read from: those rows
///   are bound by that neighbour alone;
/// - a WHOLE STAGE of a core read in stages (unit G1a), not empty, whose
///   stage read was not bound by `across`: the statement's predicate bound
///   by the neighbours that read was bound by.
///
/// A cut read is not a fact.  Without one, `None`.
fn rows_not_read_through(
    statement: &Rc<Statement>,
    across: &Rc<Statement>,
    ctx: &ExecutionContext,
) -> Option<Set<SymbolInstanceId, Whole>> {
    let key = statement_key(statement);
    let across = statement_key(across);
    if let Some(ids) = ctx.probes.resolved(key).filter(|ids| !ids.is_empty()) {
        return Some(ids.clone());
    }
    if ctx
        .compiled
        .read_from
        .get(&key)
        .is_some_and(|&neighbour| neighbour != across)
    {
        return statement
            .get_selection(ctx)
            .filter(|selection| !selection.is_empty())
            .and_then(|selection| selection.instance_ids().into_whole());
    }
    let staged = ctx.compiled.staged.get(&key)?;
    let bound_by = staged.bound_by.as_ref()?;
    (staged.how == StagedHow::Whole && !bound_by.contains(&across) && !staged.ids.is_empty())
        .then(|| Set::as_given(staged.ids.clone()))
}

/// WHAT A COMPILED READ FOUND BELOW `statement` (unit N2): its rows that
/// relate to its one statement below, where the walk down the statements
/// below ([`slots_passed_over`]'s `kept_below`) would take exactly the rows
/// that read started from.
///
/// A core read from a root inside the braces of `statement` (or a stage read
/// from its child) walked to it from its child: its candidates there are
/// what the walk would keep of every row of it, and no statement outside its
/// braces had a part in them ([`super::compiled::Below`]).  They stand for
/// the walk only where the walk would end the same way: `statement` has no
/// other statement in the core below it, and what the walk takes for that
/// child (rows not read through the line to `statement`, or what was found
/// below it in turn) is exactly the rows the read started from.  Elsewhere
/// `None`, and the walk is made as before.  Whole only: a cut read is walked
/// as before.
fn rows_read_from_below(
    statement: &Rc<Statement>,
    ctx: &ExecutionContext,
) -> Option<Set<SymbolInstanceId, Whole>> {
    let below = ctx.compiled.below.get(&statement_key(statement))?;
    let mut core = statement
        .children()
        .filter(|child| child.get_state().role != crate::statement::Role::Optional);
    let child = core.next()?;
    if core.next().is_some() || statement_key(&child) != below.from {
        return None;
    }
    let theirs = rows_not_read_through(&child, statement, ctx)
        .or_else(|| rows_read_from_below(&child, ctx))?;
    let from = below.from_rows.as_ref()?;
    (index::db_diesel::canonical_ids(theirs.iter()) == *from).then(|| below.ids.clone())
}

/// What only a source of `relation` can be, for "records what a … …".
fn recorded_by(relation: Relation) -> &'static str {
    match relation {
        Relation::Declares => "what a macro declares",
        Relation::Holds => "what a slot holds",
    }
}

/// THE STATEMENT A WORD IS ON, RESPELLED WITH ANOTHER WORD: what a notice
/// offers in place of that statement's words (roadmap unit L3: hints never
/// contradict the query).  `beside` is what [`beside_the_word`] read of the
/// statement; `word` the relationship word to write, or `None` for none.
/// The braces and the `context` lines around are left as they are, so what
/// is offered keeps everything else the user wrote.  `None` when nothing
/// would be left to write (a statement of one word offered no word), or when
/// the statement's words could not be told apart from its word.
pub(super) fn respelled(word: Option<&str>, beside: &Option<Option<String>>) -> Option<String> {
    let beside = beside.as_ref()?;
    match (word, beside) {
        (Some(word), Some(own)) => Some(format!("{word} {own}")),
        (Some(word), None) => Some(word.to_string()),
        (None, Some(own)) => Some(own.clone()),
        (None, None) => None,
    }
}

/// The words a statement wrote beside its relationship word, as written:
/// its tests, its statement words, its `unnest` or `nested`, its `hide`
/// (`Some(None)` when it wrote none).  `None` when the relationship word
/// stands between them (`func calls "x"`), so that no splice keeps them.
pub(super) fn beside_the_word(statement: &Statement) -> Option<Option<String>> {
    let command = statement.command();
    let whole = command.span();
    let (mut start, mut end) = (usize::MAX, 0usize);
    let mut words: Vec<(usize, usize)> = Vec::new();
    for term in command.own_terms() {
        if term.is_unit() {
            continue;
        }
        let span = term.span();
        // The relationship words; `unnest` and `nested` share their class
        // and are words the statement keeps.
        if term.class() == crate::verb::VerbClass::Relationship && term.traversal_mode().is_none() {
            words.push((span.start(), span.end()));
            continue;
        }
        start = start.min(span.start());
        end = end.max(span.end());
    }
    if start >= end {
        return Some(None);
    }
    if words.iter().any(|(s, _)| start < *s && *s < end) {
        return None;
    }
    Some(Some(
        whole
            .sub_span(start, end)
            .as_str()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    ))
}
