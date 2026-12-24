//! WHAT WAS NOT ASKED IS SAID (unit BN; `DECISIONS.md` §4j, "A partly asked
//! answer says so" and "The texts of the notices of §4j").
//!
//! A line selects its parent only when what the parent stands for has a
//! body (units BE, BS): unmarked, the instance at its parent end.  So an
//! unmarked statement's braces are not asked of a prototype, an `extern` or
//! a forward declaration, and an answer can be partly asked without a word
//! of it.  ONE MECHANISM says where that matters: the
//! symbols a statement's lines MET at their parent end ([`not_asked`]):
//! the parent's rows that relate along the line, the body test aside, as
//! the statement's place in the query narrows them.  A symbol none of
//! whose met instances has a body was NOT ASKED; each is told by its
//! project and by whether it has a body anywhere the request sees
//! ([`index::db_diesel::Index::bodies_of`]).  From that, three sentences,
//! each at the words of the statement it is about, in the owner's words:
//!
//! - A, A PARTLY ASKED ANSWER (the statement's answer is not empty): "N
//!   symbols in `has func` are only declared here, so `{ "x" }` was not
//!   asked of them: write `has func symbol` to ask their definitions."
//!   Counted are the symbols not asked of a project that states its bodies
//!   that have a body elsewhere: only there does `symbol` help.  A symbol
//!   declared everywhere is not counted; one whose read for a body ran out
//!   of its budget is not counted either, and the count is then "at least".
//! - B, AN INDEX THAT NEVER SAID: "the `linux` index states no bodies, so
//!   `type("file")` could not be asked about `{ has field("f_op") }`: index
//!   the project again with a current indexer."  Once per project that does
//!   not state its bodies (`index.projects.states_bodies`, read through
//!   `what_projects_state`) of which a symbol was not asked, empty answer or
//!   not.  Of such a project nothing is said to be "only declared".
//! - C, A STATEMENT ONLY DECLARED EVERYWHERE ([`only_declared`]), on an
//!   empty answer, in place of the note of the line that emptied it:
//!   "`func("printf")` is only declared in this index: it has no body to
//!   ask about `{ "size_t" }`."  Said by the compiled core where that note
//!   is made (`statement::compiled`), only when the statement's words
//!   matched, every symbol they matched is of a project that states its
//!   bodies and has no body anywhere visible, and the 12-11 sentence did not
//!   find the form with `symbol` (then that sentence stands).  Said of a
//!   statement that says `symbol` too (unit BS: a symbol with no body is
//!   not asked under the mark either), named by its words, the mark among
//!   them: "`func("printf") symbol` is only declared in this index: …".
//!
//! WHAT A LINE MET, by where the statement's rows come from:
//!
//! - A statement no other statement narrows on its side of the line (it has
//!   no parent, or it is an optional statement found through this child):
//!   what it met are the rows of its words that relate to the child's rows.
//!   Those without a body are read as the statement's own derive reads them,
//!   the body test turned round
//!   ([`index::db_diesel::Index::find_unasked_parent_instance_ids`]); whether
//!   one of their symbols was asked is whether a place of it WITH a body
//!   relates to the child's rows (`which_relate` with the parent standing
//!   for its symbol, each place asked by its own body: [`Way::AtOwnBodies`],
//!   what the unmarked statement asks, not the marked one).
//! - A statement under a parent: its rows under that parent are read from
//!   the parent's rows (as [`super::unstated_roles`] reads a statement by
//!   itself), and of those, the rows that relate to the child's rows,
//!   listing (`which_relate`, [`Way::ListsChild`], which asks nothing of the
//!   parent end): those with a body were asked, those without were not.
//!
//! A statement's lines are taken together: a symbol met without a body on
//! one line and with one on another was asked.  The child's rows are those
//! not read through the line ([`super::unstated_roles::settled_rows`]),
//! whole.  Where any of this is not known whole (a read cut where its cut
//! could hide that a symbol was asked, rows not settled), nothing is said:
//! never a wrong sentence.  A read whose cut only leaves symbols out makes
//! the count "at least".
//!
//! NOT SAID (no fourth sentence): A or B of a statement that says `symbol`
//! (its symbol is asked as a whole, through every instance, when it has a
//! body anywhere: nothing of it is "only declared here"); of a container (a
//! file nothing read is not "declared"); on lines that list their child.
//! The other siblings of the line do not narrow what it met.
//!
//! THE READS ARE BOUNDED BY ROWS READ, and all of a request's share one
//! budget ([`NOT_ASKED_REFERENCES`] and the numbers beside it): past a
//! bound, what was found is "at least", or nothing is said.  NO READ IS
//! MADE for a statement:
//!
//! - that says `symbol` (but for the one check of C), or that no line
//!   selects;
//! - when every visible project states its bodies, whose answer is empty
//!   (only C could be said, and the compiled core says it) or whose words
//!   are of containers only (a file nothing read is not "declared");
//! - one of whose lines has a child, or that has a parent, of more rows
//!   than [`NOT_ASKED_NEIGHBOUR_ROWS`], or of rows not known whole;
//! - once the request's budget of reads is spent.  The statements spend it
//!   in the order the query writes them (the compiled core's check of C
//!   first, as it runs first), so a query always speaks of the same ones.
//!
//! A CUT ANSWER IS READ LIKE ANY OTHER: the budget's sentence says what was
//! asked and kept, not that something was not asked (`data { "mutex" }`
//! on the kernel: the mutexes `DEFINE_MUTEX` makes name `mutex` only in
//! their `extern`).  Its reads reach their bounds there, and its sentence
//! says "at least N".
//!
//! The `no` unit asks [`not_asked`] of its own statement: a `no` child's
//! line selects its parent as a required child's does.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use index::db_diesel::{
    AskSide, BySymbol, Drivers, Elsewhere, InstanceBody, NodePredicate, Operand, ProjectStates,
    Traversal, TraversalMode, Way, SYMBOL_TYPE_DIRECTORY, SYMBOL_TYPE_FILE, SYMBOL_TYPE_MODULE,
};
use index::symbols::SymbolInstanceId;

use super::unstated_roles::settled_rows;
use super::{answered_nothing, line_spoken_of, names_nothing, predicate, related, way_to, Asked};
use crate::cfg::ControlFlowGraph;
use crate::diagnostic::{counted, Diagnostic};
use crate::execution_context::{statement_key, ExecutionContext};
use crate::hierarchy::Hierarchy;
use crate::statement::Statement;

/// How many instances of one symbol are read for a body elsewhere
/// ([`index::db_diesel::Index::bodies_of`]): past it, whether the symbol has
/// one is not known.  A symbol is declared in a few headers and defined in
/// one place; 64 instances without a body is a name the index merges.
pub const LOOKED_FOR_A_BODY: u64 = 64;

/// HOW MUCH THE NOTICES OF WHAT A LINE DID NOT ASK MAY READ (unit BN).
/// Every read is bounded by the rows it reads, and all of a request's are
/// counted against one budget, so that a query of many statements does not
/// multiply them.  Measured on the reindexed kernel (dev, warm): the
/// declarations without a body around the references to `u32` are 11,560 of
/// the 155,604 references, about one in thirteen, and each reference costs
/// about 5 µs to look at; reading until 10,001 such rows were found took
/// 0.8 s.
///
/// - [`NOT_ASKED_REFERENCES`] references looked at per line: 250.  Each
///   costs one probe for the declaration around it, 5 to 25 µs on the
///   kernel (`u32`: 2.6 ms for 250, `inode`, in larger files: 9.8 ms; 500
///   were 4.7 and 16.9 ms), and at `u32`'s one in thirteen they hold some
///   twenty rows without a body: a hot target says "at least";
/// - [`NOT_ASKED_ROWS`] symbols per read: the read cap the notice's reads
///   run under (64 symbols, 650 rows; an ask's budget is 200 references per
///   symbol of it, 12,800): a header's functions fit (ucx's `ib_iface.h`
///   holds 62), and past it a statement read from its parent is not
///   known whole and nothing is said, a derive says "at least N";
/// - [`NOT_ASKED_NEIGHBOUR_ROWS`] rows of a neighbour a line is read from,
///   the child or the statement's own parent: their ids are bound in every
///   read, and a large array costs planning as well as reading (a merged
///   name, `init_module`, 9,714 instances: 21 ms to plan; `mod("amdgpu")`,
///   467 places, read from for `{ }` in `mod("amdgpu") { { "spinlock_t" }
///   }`: 10 ms for no sentence) and is read from no further;
/// - [`NOT_ASKED_READS`] reads in a request.
///
/// Out of any of them, what was read is a lower bound ("at least N"), or
/// nothing is said: never a wrong sentence, never a slow answer.
pub const NOT_ASKED_REFERENCES: u64 = 250;
/// See [`NOT_ASKED_REFERENCES`].
pub const NOT_ASKED_ROWS: usize = 64;
/// See [`NOT_ASKED_REFERENCES`].
pub const NOT_ASKED_NEIGHBOUR_ROWS: usize = 256;
/// See [`NOT_ASKED_REFERENCES`].
pub const NOT_ASKED_READS: usize = 8;

/// One read of the request's budget ([`NOT_ASKED_READS`]): `false` when it
/// is spent, and the read is not made.
pub(super) fn spend(ctx: &ExecutionContext) -> bool {
    let left = ctx.not_asked_reads.get();
    if left == 0 {
        return false;
    }
    ctx.not_asked_reads.set(left - 1);
    true
}

/// The request's visibility under the notice's read cap ([`NOT_ASKED_ROWS`]).
pub(super) fn bounded(ctx: &ExecutionContext) -> index::db_diesel::EphContext {
    let mut eph = ctx.eph.clone();
    eph.set_read_cap(NOT_ASKED_ROWS);
    eph
}

/// The symbols of these types are containers: what a line does not ask of
/// them is a file nothing read, which is not "declared".
const CONTAINERS: [i32; 3] = [SYMBOL_TYPE_FILE, SYMBOL_TYPE_MODULE, SYMBOL_TYPE_DIRECTORY];

/// A symbol a statement's lines met and did not ask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Unasked {
    pub project: i32,
    pub symbol_type: i32,
    /// Whether it has a body anywhere the request sees.
    pub elsewhere: Elsewhere,
}

/// WHAT THE LINES THAT SELECT A STATEMENT DID NOT ASK OF IT ([`not_asked`]).
#[derive(Debug, Clone, Default)]
pub(crate) struct NotAsked {
    /// The symbols they met none of whose met instances has a body, by id.
    pub unasked: BTreeMap<i64, Unasked>,
    /// A read stopped at its limit: there may be more of them.
    pub at_least: bool,
}

/// What one line met, before its symbols are judged with the others'.
enum Line {
    /// Read from the child's rows: the rows without a body that relate
    /// (`candidates`), whose symbols' places with a body are asked about
    /// against `children` once every line is read.
    Derived {
        child: Rc<Statement>,
        children: Operand<SymbolInstanceId>,
        candidates: Vec<SymbolInstanceId>,
    },
    /// Read from the statement's rows under its parent: what relates, each
    /// row told by whether it has a body.
    Listed { met: Vec<InstanceBody> },
}

/// WHAT THE LINES THAT SELECT `parent` MET AND DID NOT ASK (the module
/// doc).  `None` where it is not known whole, or no line selects it.
pub(crate) async fn not_asked(
    parent: &Rc<Statement>,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<NotAsked>> {
    if parent.stands_for_symbols() {
        return Ok(None);
    }
    let children: Vec<Rc<Statement>> = parent
        .children()
        .filter(|child| way_to(child) == Way::SelectsParent && line_spoken_of(child))
        .collect();
    if children.is_empty() {
        return Ok(None);
    }
    let mut lines: Vec<Line> = Vec::new();
    let mut at_least = false;
    for child in &children {
        let Some((line, cut)) = read_line(child, parent, ctx, cfg).await? else {
            return Ok(None);
        };
        at_least |= cut;
        lines.push(line);
    }
    // The rows met without a body, every line's.
    let mut candidates: Vec<SymbolInstanceId> = Vec::new();
    let mut known: HashMap<SymbolInstanceId, InstanceBody> = HashMap::new();
    for line in &lines {
        match line {
            Line::Derived { candidates: c, .. } => candidates.extend(c.iter().copied()),
            Line::Listed { met } => {
                for row in met.iter().filter(|row| !row.body) {
                    candidates.push(row.instance);
                    known.insert(row.instance, row.clone());
                }
            }
        }
    }
    if candidates.is_empty() {
        return Ok(Some(NotAsked::default()));
    }
    let candidates = index::db_diesel::canonical_ids(candidates);
    let eph = bounded(ctx);
    // Which of their symbols a line asked: a place of it with a body that
    // the line met.
    let mut asked: HashSet<i64> = HashSet::new();
    let unknown: Vec<SymbolInstanceId> = candidates
        .iter()
        .copied()
        .filter(|id| !known.contains_key(id))
        .collect();
    if !unknown.is_empty() {
        if !spend(ctx) {
            return Ok(None);
        }
        for row in cfg
            .index
            .bodies_of(&unknown, ctx.looked_for_a_body, &eph)
            .await?
        {
            known.insert(row.instance, row);
        }
    }
    for line in &lines {
        match line {
            Line::Listed { met } => {
                asked.extend(met.iter().filter(|row| row.body).map(|row| row.symbol));
            }
            Line::Derived {
                child, children, ..
            } => {
                // From the candidates' side: they are a few rows, the
                // child may be a target of hundreds of thousands.
                if !spend(ctx) {
                    return Ok(None);
                }
                let related = cfg
                    .index
                    .which_relate_inside_parents(
                        &Operand::Whole(index::db_diesel::Set::as_given(candidates.clone())),
                        children,
                        AskSide::Parents,
                        BySymbol {
                            parents: true,
                            children: child.stands_for_symbols(),
                        },
                        child.edge_expr().row_test(),
                        Way::AtOwnBodies,
                        &eph,
                    )
                    .await?;
                if !related.whole {
                    return Ok(None);
                }
                asked.extend(
                    related
                        .ids
                        .iter()
                        .filter_map(|id| known.get(id))
                        .map(|row| row.symbol),
                );
            }
        }
    }
    let unasked = candidates
        .iter()
        .filter_map(|id| known.get(id))
        .filter(|row| !asked.contains(&row.symbol))
        .map(|row| {
            (
                row.symbol,
                Unasked {
                    project: row.project,
                    symbol_type: row.symbol_type,
                    elsewhere: row.elsewhere,
                },
            )
        })
        .collect();
    Ok(Some(NotAsked { unasked, at_least }))
}

/// What the line between `parent` and `child` met ([`Line`]), and whether
/// a read of it stopped at its limit (its symbols are then some of them).
/// `None` where it cannot be known whole.
async fn read_line(
    child: &Rc<Statement>,
    parent: &Rc<Statement>,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<(Line, bool)>> {
    let edge = child.edge_expr().row_test();
    if !edge.has() && edge.refs().is_none() {
        return Ok(None);
    }
    // A `no` line tests every row of its parent: what it relates to keeps
    // it or not, and a row without a body was not asked whatever it relates
    // to (unit NO3).
    if matches!(child.kind(), crate::statement::ChildKind::No) {
        return no_line(parent, ctx, cfg).await;
    }
    let Some(children) = settled_rows(child, parent, ctx) else {
        return Ok(None);
    };
    if children.ids().len() > NOT_ASKED_NEIGHBOUR_ROWS {
        return Ok(None);
    }
    let children = Operand::Whole(children);
    let eph = bounded(ctx);
    let parts = predicate(parent)
        .map(|own| vec![own.filter().clone()])
        .unwrap_or_default();
    let above = parent.parent().and_then(|p| p.upgrade());
    let found_through_child = ctx
        .compiled
        .read_from
        .get(&statement_key(parent))
        .is_some_and(|&from| from == statement_key(child));
    match above {
        Some(above) if !found_through_child => {
            // Its rows under its parent, read from the parent's.
            let Some(theirs) = settled_rows(&above, parent, ctx) else {
                return Ok(None);
            };
            if theirs.ids().len() > NOT_ASKED_NEIGHBOUR_ROWS {
                return Ok(None);
            }
            if !spend(ctx) {
                return Ok(None);
            }
            let rows = related(
                Asked::Child,
                parent,
                &Operand::Whole(theirs),
                parent.edge_expr().row_test(),
                parts,
                Drivers::Things {
                    by_symbol: above.stands_for_symbols(),
                },
                &eph,
                cfg,
            )
            .await?;
            if rows.is_cut() || !spend(ctx) {
                return Ok(None);
            }
            // From the statement's side: its rows are bounded by the read
            // cap, the child may be a target of thousands of references.
            let met = cfg
                .index
                .which_relate_inside_parents(
                    &rows,
                    &children,
                    AskSide::Parents,
                    BySymbol {
                        parents: false,
                        children: child.stands_for_symbols(),
                    },
                    edge,
                    Way::ListsChild,
                    &eph,
                )
                .await?;
            if !met.whole {
                return Ok(None);
            }
            if met.ids.is_empty() {
                return Ok(Some((Line::Listed { met: vec![] }, false)));
            }
            if !spend(ctx) {
                return Ok(None);
            }
            let met = cfg
                .index
                .bodies_of(&met.ids, ctx.looked_for_a_body, &eph)
                .await?;
            Ok(Some((Line::Listed { met }, false)))
        }
        _ => {
            // Nothing narrows it on its side: the rows of its words without
            // a body that relate to the child's, read as its own derive
            // reads them.
            let mode = parent.listing_mode();
            let traversal = if names_nothing(parent) && mode != TraversalMode::Unnest {
                Traversal::default().innermost_only(mode)
            } else {
                Traversal::default()
            };
            if !spend(ctx) {
                return Ok(None);
            }
            let derived = cfg
                .index
                .find_unasked_parent_instance_ids(
                    &children,
                    child.stands_for_symbols(),
                    edge,
                    &traversal,
                    &NodePredicate::and(parts),
                    ctx.not_asked_references,
                    &eph,
                )
                .await?;
            let cut = derived.ids.is_cut();
            let candidates = super::bound(&derived.ids).to_vec();
            Ok(Some((
                Line::Derived {
                    child: child.clone(),
                    children,
                    candidates,
                },
                cut,
            )))
        }
    }
}

/// WHAT A `no` LINE MET (unit NO3): every row of its parent as the
/// parent's place in the query narrows it, the `no` test aside: under its
/// parent, its rows read from the parent's (as [`read_line`] reads them);
/// at the top, or found through a child, the rows of its words, whole.
async fn no_line(
    parent: &Rc<Statement>,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<(Line, bool)>> {
    let eph = bounded(ctx);
    let above = parent.parent().and_then(|p| p.upgrade());
    let rows: Vec<SymbolInstanceId> = match above {
        Some(above)
            if ctx
                .compiled
                .read_from
                .get(&statement_key(parent))
                .is_none_or(|&from| from == statement_key(&above)) =>
        {
            let Some(theirs) = settled_rows(&above, parent, ctx) else {
                return Ok(None);
            };
            if theirs.ids().len() > NOT_ASKED_NEIGHBOUR_ROWS || !spend(ctx) {
                return Ok(None);
            }
            let parts = predicate(parent)
                .map(|own| vec![own.filter().clone()])
                .unwrap_or_default();
            let rows = related(
                Asked::Child,
                parent,
                &Operand::Whole(theirs),
                parent.edge_expr().row_test(),
                parts,
                Drivers::Things {
                    by_symbol: above.stands_for_symbols(),
                },
                &eph,
                cfg,
            )
            .await?;
            if rows.is_cut() {
                return Ok(None);
            }
            super::bound(&rows).to_vec()
        }
        Some(_) => return Ok(None),
        None => match ctx.probes.resolved(statement_key(parent)) {
            Some(rows) => rows.ids().to_vec(),
            None => return Ok(None),
        },
    };
    if rows.len() > NOT_ASKED_NEIGHBOUR_ROWS {
        return Ok(None);
    }
    if rows.is_empty() {
        return Ok(Some((Line::Listed { met: vec![] }, false)));
    }
    if !spend(ctx) {
        return Ok(None);
    }
    let met = cfg
        .index
        .bodies_of(&rows, ctx.looked_for_a_body, &eph)
        .await?;
    Ok(Some((Line::Listed { met }, false)))
}

/// What is said of `parent` (sentences A and B of the module doc): each
/// sentence once, at its words.
pub(super) async fn said(
    parent: &Rc<Statement>,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Vec<String>> {
    if parent.stands_for_symbols()
        || !parent
            .children()
            .any(|c| way_to(&c) == Way::SelectsParent && line_spoken_of(&c))
    {
        return Ok(vec![]);
    }
    // Under `no` alone the 12-11 sentence, which an empty answer gets of a
    // line that found nothing related, has nothing to say (relating to
    // nothing is what keeps the parent): A is said of an empty answer too
    // (unit NO3).
    let only_no = parent
        .children()
        .filter(|c| way_to(c) == Way::SelectsParent && !c.is_context_line())
        .all(|c| matches!(c.kind(), crate::statement::ChildKind::No));
    let empty = answered_nothing(parent, ctx) && !only_no;
    let states = cfg.index.what_projects_state().await?;
    // Every index says what has a body (a project of id 0 or less is no
    // upload: the canary): then only A can be said, of an answer that is
    // not empty and of a statement that is no container.
    let all_state = states
        .iter()
        .all(|state| state.states_bodies || state.project <= 0);
    let container =
        predicate(parent).is_some_and(|own| crate::verb::only_of_types(own.filter(), &CONTAINERS));
    if all_state && (empty || container) {
        return Ok(vec![]);
    }
    let Some(not_asked) = not_asked(parent, ctx, cfg).await? else {
        return Ok(vec![]);
    };
    Ok(sentences(parent, &not_asked, &states, empty))
}

/// Sentences A and B of what `not_asked` holds of `parent`.
fn sentences(
    parent: &Statement,
    not_asked: &NotAsked,
    states: &[ProjectStates],
    empty: bool,
) -> Vec<String> {
    let state = |project: i32| states.iter().find(|state| state.project == project);
    let mut said = Vec::new();
    // B: once per project that never said, by name.
    let never: BTreeSet<&str> = not_asked
        .unasked
        .values()
        .filter_map(|symbol| state(symbol.project))
        .filter(|state| !state.states_bodies)
        .map(|state| state.name.as_str())
        .collect();
    for project in never {
        said.push(never_said(project, parent));
    }
    // A: of a project that states its bodies, the symbols `symbol` would
    // ask, on an answer that is not empty.
    if !empty {
        let declared = not_asked.unasked.values().filter(|symbol| {
            state(symbol.project).is_some_and(|state| state.states_bodies)
                && !CONTAINERS.contains(&symbol.symbol_type)
        });
        let (mut defined, mut not_known) = (0usize, false);
        for symbol in declared {
            match symbol.elsewhere {
                Elsewhere::Body => defined += 1,
                Elsewhere::NotKnown => not_known = true,
                Elsewhere::NoBody => {}
            }
        }
        if defined > 0 {
            said.push(partly_asked(
                parent,
                defined,
                not_asked.at_least || not_known,
            ));
        }
    }
    said
}

/// C, A STATEMENT ONLY DECLARED EVERYWHERE (the module doc): what an empty
/// core says in place of the note of the line that emptied it, of the
/// statement `parent` at that line's parent end.  `None` unless every
/// symbol its words matched (its probe's rows, whole) is of a project that
/// states its bodies, is no container, and has no body anywhere visible.
/// The same of a statement that says `symbol` (unit BS): under the mark a
/// symbol with no body is not asked either, and the sentence names the
/// statement by its words, the mark among them.
pub(crate) async fn only_declared(
    parent: &Rc<Statement>,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<Diagnostic>> {
    let Some(rows) = ctx
        .probes
        .resolved(statement_key(parent))
        .filter(|rows| !rows.is_empty())
    else {
        return Ok(None);
    };
    if rows.ids().len() > NOT_ASKED_ROWS || !spend(ctx) {
        return Ok(None);
    }
    let states = cfg.index.what_projects_state().await?;
    let rows = cfg
        .index
        .bodies_of(rows.ids(), ctx.looked_for_a_body, &ctx.eph)
        .await?;
    let declared = !rows.is_empty()
        && rows.iter().all(|row| {
            !row.body
                && row.elsewhere == Elsewhere::NoBody
                && !CONTAINERS.contains(&row.symbol_type)
                && states
                    .iter()
                    .any(|state| state.project == row.project && state.states_bodies)
        });
    Ok(declared.then(|| {
        Diagnostic::passed_over(parent.command().place().clone(), only_declared_text(parent))
    }))
}

/// The braces of a statement as a message quotes them: its text after its
/// words, or the whole of a statement that wrote none.
pub(super) fn braces(statement: &Statement) -> String {
    let command = statement.command();
    let whole = command.span();
    let text = match command.words() {
        Some(words) => whole.input()[words.end()..whole.end()].trim().to_string(),
        None => whole.as_str().trim().to_string(),
    };
    Diagnostic::quote(&text)
}

/// A: "N symbols in `has func` are only declared here, so `{ "x" }` was not
/// asked of them: write `has func symbol` to ask their definitions."
fn partly_asked(statement: &Statement, count: usize, at_least: bool) -> String {
    let one = count == 1 && !at_least;
    let (are, them, their) = if one {
        ("is", "it", "its definition")
    } else {
        ("are", "them", "their definitions")
    };
    format!(
        "{} in `{}` {are} only declared here, so `{}` was not asked of {them}: write `{}` to \
         ask {their}.",
        counted(count, at_least, "symbol", "symbols"),
        statement.command().name(),
        braces(statement),
        statement.command().with_symbol(),
    )
}

/// B: "the `linux` index states no bodies, so `type("file")` could not be
/// asked about `{ has field("f_op") }`: index the project again with a
/// current indexer."
fn never_said(project: &str, statement: &Statement) -> String {
    format!(
        "the `{project}` index states no bodies, so `{}` could not be asked about `{}`: index \
         the project again with a current indexer.",
        statement.command().name(),
        braces(statement),
    )
}

/// C: "`func("printf")` is only declared in this index: it has no body to
/// ask about `{ "size_t" }`."
fn only_declared_text(statement: &Statement) -> String {
    format!(
        "`{}` is only declared in this index: it has no body to ask about `{}`.",
        statement.command().name(),
        braces(statement),
    )
}
