use crate::cfg::{ControlFlowGraph, EdgeList, HasEdge, HasEdgeList, NodeList, SymbolNodeId};
use crate::command::{Command, ComputeResult, LabeledStatements};
use crate::diagnostic::{Diagnostic, DiagnosticKind, Narrowing};
use crate::execution_context::{statement_key, ExecutionContext};
use crate::execution_state::{
    DependencyRole, ExecutionState, StatementDependency, StatementDependent,
};
use crate::hierarchy::Hierarchy;
use crate::name_pattern::NamePattern;
use crate::offset_range::range_bounds_to_offsets;
use crate::parser::Rule;
use crate::relationship::Relationship;
use crate::scope::{Scope, StatementIter};
use crate::verb::{
    name_filter, typed_selector_text, typed_selectors_for, word_a_bare_name_cannot_replace,
    LabelResolutions,
};
use anyhow::Result;
use index::db_diesel::{
    ChildReference, CompositeFilter, EphContext, ImplicitEdge, NodePredicate, Operand,
    ParentReference, ScopeContext, Selection, Set, TraversalMode, Whole,
};
use index::edge::{Edge, EdgeExpr};
use index::roles::Stated;
use index::symbols::{FileId, Occurrence, SymbolId, SymbolInstanceId};
use std::cell::{Ref, RefCell, RefMut};
use std::collections::HashMap;
use std::collections::HashSet;
use std::fmt::Debug;
use std::future::Future;
use std::pin::Pin;
use std::rc::{Rc, Weak};

mod anchor;
pub(crate) mod compiled;
pub(crate) mod context;
mod core;
mod drawn;
pub(crate) mod given;
pub(crate) mod hidden;
pub(crate) mod members;
pub(crate) mod notices;
pub(crate) mod optional;
mod parse;
pub(crate) mod predicate;
pub(crate) mod probe;
pub(crate) mod role;
mod scope_helpers;
pub(crate) mod set_value;
pub mod shown;
pub(crate) mod staged;
mod under_no;

pub use self::context::BlockContext;
pub use self::core::Role;
pub use self::drawn::{ChildKind, Selects};
pub use self::parse::{build_dependency_graph, build_empty_statement, build_statement};
pub(crate) use self::parse::{is_context_line, CONTEXT_BEGINS_ITS_LINE};
pub use self::predicate::StatementPredicate;
pub use self::shown::{Shown, StatementCut};

use self::scope_helpers::{build_children_scope, build_family_demands, build_parent_scope};
use index::db_diesel::sql_trace::{issued_for, Issuer, Step};
use index::db_diesel::{FamilyDemands, ReadBound};

pub struct ExecutionResult {
    pub nodes: NodeList,
    pub edges: EdgeList,
    pub has_edges: HasEdgeList,
    pub warnings: Vec<Diagnostic>,
    /// Symbols whose implicit out-edge list hit the per-node `edge_cap`
    /// (assembly capping) — an invitation to fetch the rest per node, never
    /// an incompleteness warning.
    pub edges_truncated: Vec<SymbolId>,
    /// The symbols of `nodes` the answer shows under the per-statement
    /// symbol cap ([`Shown`]): decided once, before the edge reads, which
    /// read among the shown symbols' instances only.  `nodes` holds every
    /// symbol the statements kept; what is shipped is `nodes` among these.
    pub shown: Shown,
    /// The read of the shown symbols' comments stopped at its limit
    /// ([`index::db_diesel::Index::comments_of`]): a node may lack a comment
    /// of its symbol.  Assembly capping, like `edges_truncated`: an
    /// invitation to page a node's instances, never a warning.
    pub comments_cut: bool,
}

impl ExecutionResult {
    pub fn new(
        nodes: NodeList,
        edges: EdgeList,
        has_edges: HasEdgeList,
        warnings: Vec<Diagnostic>,
        edges_truncated: Vec<SymbolId>,
        shown: Shown,
        comments_cut: bool,
    ) -> ExecutionResult {
        ExecutionResult {
            nodes,
            edges,
            has_edges,
            warnings,
            edges_truncated,
            shown,
            comments_cut,
        }
    }
}

/// Statement-level enrichment of the `NoMatch` warnings that carry a typed
/// name.  One law: **a no-match warning suggests only what would match if
/// typed.**  Done here, once, after all statements have executed — the index
/// and visible projects are available, and it keeps the DB side-effect out
/// of the selector's compute.
///
/// Two questions, in order:
///
/// 1. Does the name exist, under some type?  Each `word("name")` selector is
///    probed with the predicate that selector itself runs
///    ([`typed_selectors_for`]), so the answer is what typing it would find.
///    Those that match are the suggestions, minus the one the query already
///    wrote: `func("module_mutex")` is told `data("module_mutex")`, and a bare
///    `"/src/a.c"` is told `file("/src/a.c")` — a file is not found by its
///    bare name, and the old name-only probe concluded it did not exist and
///    then "suggested" the string just typed.  `name_exists` is set either
///    way: this is not a typo, and when no other spelling is left the
///    renderer points at `project(...)` and the scope instead.
/// 2. Otherwise it is a typo: the nearest existing names, each spelled so
///    that it selects — a file or directory as `file("…")` / `dir("…")`.
///
/// A warning inside a statement whose empty answer hiding explains
/// (`emptied`, the statements' `(start, end)`) is left as it is: every
/// spelling of the name would be hidden there as well, and the hiding notice
/// says what does find it.
async fn enrich_no_match_suggestions(
    warnings: &mut [Diagnostic],
    emptied: &[(usize, usize)],
    typed: &[TypedStatement],
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) {
    const MAX_SUGGESTIONS: usize = 5;
    let project_ids: Vec<i32> = ctx.eph.roots().iter().map(|r| r.project_id).collect();
    if project_ids.is_empty() {
        return;
    }
    let visible_ids = ctx.eph.visible_ids();
    for w in warnings.iter_mut() {
        if w.kind != DiagnosticKind::NoMatch {
            continue;
        }
        if emptied
            .iter()
            .any(|(start, end)| *start <= w.start() && w.end() <= *end)
        {
            continue;
        }
        let Some(token) = w.token.clone() else {
            continue;
        };
        // What the query wrote, to keep a selector from being told to type
        // itself: `data("x")` that misses is not helped by `data("x")`.
        let written = w.span.as_str().trim().to_string();
        // WHAT A HINT OFFERS STANDS IN PLACE OF WHAT IT IS ABOUT, AND HELPS
        // THERE (roadmap unit L4b).  A spelling of the name stands in place
        // of the warning's words: where those are more than the name (`g"x.*"
        // and "y"`, a no-match on a whole expression) it would drop the rest,
        // and nothing is offered; and it is asked together with the
        // statement's other tests (a `project(…)` beside it or on a
        // `context` line, the hidden set), so that what is offered finds
        // something there.
        let alone = names_the_token_alone(&written, &token);
        let rest: Vec<CompositeFilter> = typed
            .iter()
            .find(|t| t.holds(w))
            .map(|t| t.rest(w))
            .unwrap_or_default();
        let with_rest = |filter: CompositeFilter| {
            if rest.is_empty() {
                filter
            } else {
                CompositeFilter::and(
                    std::iter::once(filter)
                        .chain(rest.iter().cloned())
                        .collect(),
                )
            }
        };
        let wrote = |text: &str| {
            let word = text.split('(').next().unwrap_or(text);
            written == text || written.starts_with(&format!("{word}("))
        };

        let mut failed = false;
        let mut exists_as: Vec<String> = Vec::new();
        for (text, filter) in typed_selectors_for(&token) {
            match cfg
                .index
                .has_symbol_matching(&NodePredicate::new(with_rest(filter)), &ctx.eph)
                .await
            {
                Ok(true) => exists_as.push(text),
                Ok(false) => {}
                Err(e) => {
                    tracing::debug!("existence check for {:?} failed: {}", text, e);
                    failed = true;
                    break;
                }
            }
        }
        if failed {
            continue;
        }
        // A typed spelling is offered in place of the name; where the
        // statement writes a type of its own beside it, that spelling would
        // be a second type expression, which the statement refuses
        // (`not func "a"` told `func("a")`: roadmap unit L3, hints never
        // contradict the query).  The name is real all the same.
        if !exists_as.is_empty() && typed.iter().any(|t| t.types_beside(w)) {
            w.name_exists = true;
            continue;
        }
        // The bare name's own predicate, for whatever it reaches that no
        // typed spelling did.
        if exists_as.is_empty() {
            let filter = name_filter(&NamePattern::Exact(token.clone()));
            match cfg
                .index
                .has_symbol_matching(&NodePredicate::new(filter), &ctx.eph)
                .await
            {
                Ok(true) => {
                    w.name_exists = true;
                    continue;
                }
                Ok(false) => {}
                Err(e) => {
                    tracing::debug!("existence check for {:?} failed: {}", token, e);
                    continue;
                }
            }
        }

        if !exists_as.is_empty() {
            // The name is real; a filter (type, project, scope) emptied the
            // selection.
            w.name_exists = true;
            if alone {
                w.suggestions = exists_as.into_iter().filter(|text| !wrote(text)).collect();
            }
        } else if !alone {
            // A spelled-out name in place of more than the name would drop
            // the rest of what was written.
        } else {
            match cfg
                .index
                .suggest_symbol_names(&token, &project_ids, &visible_ids, MAX_SUGGESTIONS)
                .await
            {
                Ok(names) => {
                    w.suggestions = names
                        .into_iter()
                        .filter(|(name, _)| *name != token)
                        .map(
                            |(name, types)| match word_a_bare_name_cannot_replace(&types) {
                                Some(word) => typed_selector_text(word, &name),
                                None => name,
                            },
                        )
                        .collect()
                }
                Err(e) => tracing::debug!("name suggestions for {:?} failed: {}", token, e),
            }
        }
    }
}

/// Whether `written`, the words a no-match warning is about, are one name
/// selector for `token` and nothing else: `"x"` or `word("x")`.  Read by
/// characters, as the grammar writes them.
fn names_the_token_alone(written: &str, token: &str) -> bool {
    let Some(open) = written.find('"') else {
        return false;
    };
    let head = &written[..open];
    let head_ok = head.is_empty()
        || head.strip_suffix('(').is_some_and(|word| {
            !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
    let tail = if head.is_empty() { "\"" } else { "\")" };
    let inner = written[open + 1..].strip_suffix(tail);
    head_ok && inner.is_some_and(|inner| inner.replace("\\\"", "\"").replace("\\\\", "\\") == token)
}

/// Where a statement's own words stand, where its own type words stand, and
/// its other tests: what [`enrich_no_match_suggestions`] needs to know
/// whether a typed spelling of a name could stand in the name's place, and
/// what it would be asked together with there.
struct TypedStatement {
    words: (usize, usize),
    types: Vec<(usize, usize)>,
    /// Every filter term of the statement (its block's included) but a
    /// type, with where it is written.
    tests: Vec<((usize, usize), CompositeFilter)>,
    /// The hidden set of the statement.
    hidden: Vec<CompositeFilter>,
}

impl TypedStatement {
    fn of(statement: &Statement) -> TypedStatement {
        let span = statement.command().place();
        TypedStatement {
            words: (span.start(), span.end()),
            types: statement
                .command()
                .own_terms()
                .filter(|term| term.kinds().contains(&crate::verb::Kind::Type))
                .map(|term| (term.span().start(), term.span().end()))
                .collect(),
            // A typed spelling sets the statement's type, which replaces a
            // type its block holds: such a term is no test of the spelling.
            tests: statement
                .command()
                .all_verbs()
                .filter(|term| term.class() == crate::verb::VerbClass::Predicate)
                .filter(|term| !term.kinds().contains(&crate::verb::Kind::Type))
                .filter_map(|term| {
                    let filter = term.as_filter()?.get_composite_filter()?;
                    Some(((term.span().start(), term.span().end()), filter))
                })
                .collect(),
            hidden: hidden::hidden_set(statement.command()),
        }
    }

    /// The warning is about words of this statement.
    fn holds(&self, warning: &Diagnostic) -> bool {
        self.words.0 <= warning.start() && warning.end() <= self.words.1
    }

    /// The statement's tests other than the warning's words, and its hidden
    /// set: what a spelling put in place of those words is asked with.
    fn rest(&self, warning: &Diagnostic) -> Vec<CompositeFilter> {
        let (start, end) = (warning.start(), warning.end());
        self.tests
            .iter()
            .filter(|((s, e), _)| !(start <= *s && *e <= end))
            .map(|(_, filter)| filter.clone())
            .chain(self.hidden.iter().cloned())
            .collect()
    }

    /// The warning is about a word of this statement, and the statement
    /// writes a type that is not that word, nor holds it.
    fn types_beside(&self, warning: &Diagnostic) -> bool {
        let (start, end) = (warning.start(), warning.end());
        self.words.0 <= start
            && end <= self.words.1
            && self.types.iter().any(|(s, e)| !(*s <= start && end <= *e))
    }
}

/// Scope construction for a statement's READ phase (Phase R), and the
/// bound its read runs under: the request's read cap, for every statement
/// alike (unit U2b: its own rows kept to the cap in symbols, its families
/// to the safety limit).  The answer's symbol cap bounds what is shown,
/// after the reads, and no read.
fn stage_read(
    ctx: &ExecutionContext,
    statement: &Rc<Statement>,
) -> (
    EphContext,
    ScopeContext,
    ScopeContext,
    FamilyDemands,
    ReadBound,
) {
    let eph = ctx.eph.clone();
    let parent_scope = build_parent_scope(statement, ctx);
    let children_scope = build_children_scope(statement, ctx);
    let demands = build_family_demands(statement);
    let bound = ReadBound::of(&eph);
    (eph, parent_scope, children_scope, demands, bound)
}

/// Phase-M handoff to the Phase-R batch: one substatement's
/// materialised layer ids, its `(root, layer)` entries (pushed by
/// the executor as part of the TREE's single materialisation), and Phase-M
/// warnings.
struct Staged {
    statement: Rc<Statement>,
    layer_ids: Vec<i64>,
    layers: Vec<(i64, i64)>,
    warnings: Vec<Diagnostic>,
}

/// The sequential prep half of one substatement's Phase M: everything
/// that reads `ExecutionContext` — `@label` resolution and parent-scope
/// construction — done up front so the materialise fan-out itself needs
/// no `ctx` at all (the concurrent futures borrow only `cfg`, the
/// pre-tree snapshot, and this struct).
struct PreparedMaterialise {
    statement: Rc<Statement>,
    resolved: LabelResolutions,
    parent_scope: ScopeContext,
}

/// Prepare one substatement of Phase M: `@label` resolution and scope
/// construction, both cheap immutable reads of `ctx`.
///
/// The parse-time ordering rule guarantees every label dep lives in an
/// EARLIER tree, answered whole before this tree started — so
/// resolution just reads the dependency's final selection; nothing
/// a tree-mate's materialisation could change.  That independence is
/// what lets the executor prepare ALL of a tree's substatements before
/// fanning their materialisations out concurrently.
fn prepare_materialise(ctx: &ExecutionContext, statement: &Rc<Statement>) -> PreparedMaterialise {
    let mut resolved = LabelResolutions::new();
    let label_deps: Vec<(Rc<Statement>, Rc<str>)> = statement
        .get_state()
        .dependencies
        .iter()
        .filter_map(|d| match &d.dependency_role {
            DependencyRole::PreSeedLabel(label) => Some((d.dependency.clone(), label.clone())),
            _ => None,
        })
        .collect();
    for (dep_stmt, label) in label_deps {
        if let Some(sel) = dep_stmt.get_selection(ctx) {
            // A cut label resolves to the symbols it has: the layer is made
            // of those.
            let symbols = match sel.symbol_ids() {
                Operand::Whole(symbols) => symbols.into_ids(),
                Operand::Cut(symbols) => symbols.legacy_cut_ids().to_vec(),
            };
            let ids = canonical_ids(symbols.into_iter().map(SymbolId::get));
            if ids.is_empty() {
                tracing::warn!(
                    label = %label,
                    "ephemeral verb '@{}' resolved to 0 symbols; \
                     layer will emit no rows",
                    label,
                );
            }
            resolved.insert(label, ids);
        } else {
            tracing::warn!(
                label = %label,
                "ephemeral verb '@{}' labelled statement has no \
                 selection at resolution time; layer will emit no rows",
                label,
            );
        }
    }

    // Condition-based by construction: nothing in this tree has a
    // selection yet, so the fused scope is the parent's filter.
    let parent_scope = build_parent_scope(statement, ctx);
    PreparedMaterialise {
        statement: statement.clone(),
        resolved,
        parent_scope,
    }
}

#[derive(Debug)]
pub struct Statement {
    pub command: Command,
    /// The predicate `command` says, folded once when the statement is made:
    /// the command is final by then.
    predicate: StatementPredicate,
    pub scope: Rc<dyn Scope>,
    pub parent: RefCell<Option<Weak<Statement>>>,
    pub execution_state: RefCell<ExecutionState>,
    /// The record of the block the statement is written in: what it
    /// inherits, beside its own command, and its relationship to its parent.
    context: BlockContext,
    /// How far this statement's scope reaches into the containment tree.
    /// By default every descendant whose symbol is not folded, at any depth.
    /// `nested` narrows it to one structural level, `unnest` widens it to
    /// folded symbols too.  The same knob drives upward HAS derivation.
    pub mode: TraversalMode,
    /// How it stands to its parent: required, optional, or drawn
    /// ([`ChildKind`]).
    kind: ChildKind,
    /// Written with `quiet` (decision 23): a top-level statement computed,
    /// its labels included, of which nothing is drawn.
    quiet: bool,
    /// Written with `symbol` (`DECISIONS.md` §4h): the statement stands for
    /// the symbols of its instances, the union of their instances, and its
    /// braces hold of one of those symbols; unmarked it stands for
    /// instances, each judged alone.
    symbols: bool,
    /// A `context` line: no statement of its own, kept among the top-level
    /// statements in the order written (`crate::parser`).
    context_line: bool,
    /// The refusal of a statement that starts from nothing definite
    /// ([`anchor`]), made when it was parsed and given when the query runs,
    /// before anything is read.
    refused: RefCell<Option<pest::error::Error<Rule>>>,
    /// Where the word `forced` stands, on a statement written with it: what
    /// a refusal of the drawn statement stands at ([`under_no`]).
    forced_word: RefCell<Option<crate::span::Span>>,
}

impl Statement {
    pub fn new(command: Command, context: BlockContext, scope: Rc<dyn Scope>) -> Rc<Statement> {
        Statement::new_full(
            command,
            context,
            scope,
            TraversalMode::Unfolded,
            ChildKind::Plain,
            false,
            false,
            false,
        )
    }

    pub fn new_full(
        command: Command,
        context: BlockContext,
        scope: Rc<dyn Scope>,
        mode: TraversalMode,
        kind: ChildKind,
        quiet: bool,
        symbols: bool,
        context_line: bool,
    ) -> Rc<Statement> {
        // Every statement is made here, from a command the parser has
        // finished (the terms its block holds cloned, those its own replace
        // removed),
        // so this is the one place its predicate is folded, and the one
        // place its record is held to its command.
        if cfg!(debug_assertions) {
            if let Err(mismatch) = context.describes(&command) {
                panic!(
                    "the record of `{}` does not describe its command: {mismatch}",
                    command.span().as_str()
                );
            }
        }
        let predicate = StatementPredicate::of(&command, hidden::hidden_set(&command));
        Rc::new(Statement {
            command,
            predicate,
            scope,
            parent: RefCell::new(None),
            execution_state: RefCell::new(ExecutionState::new()),
            context,
            mode,
            kind,
            quiet,
            symbols,
            context_line,
            refused: RefCell::new(None),
            forced_word: RefCell::new(None),
        })
    }

    /// Refuse to run this statement, with `error`, when the query runs.
    pub(super) fn refuse_when_run(&self, error: pest::error::Error<Rule>) {
        *self.refused.borrow_mut() = Some(error);
    }

    /// Record where the word `forced` stands on this statement.
    pub(super) fn set_forced_word(&self, place: crate::span::Span) {
        *self.forced_word.borrow_mut() = Some(place);
    }

    /// Where the word `forced` stands, on a statement written with it.
    pub(crate) fn forced_word(&self) -> Option<crate::span::Span> {
        self.forced_word.borrow().clone()
    }

    /// The refusal made when the statement was parsed, if one was.
    pub(crate) fn refused(&self) -> Option<pest::error::Error<Rule>> {
        self.refused.borrow().clone()
    }

    /// A `context` line: it holds words for its block and is no statement
    /// of its own, so nothing is asked of it as of a statement (the
    /// top-level refusal, [`anchor`]).
    pub fn is_context_line(&self) -> bool {
        self.context_line
    }

    /// Written with `quiet`: computed and not drawn.
    pub fn is_quiet(&self) -> bool {
        self.quiet
    }

    /// Written with `symbol` (`DECISIONS.md` §4h): the statement stands for
    /// symbols (each the union of its instances), not for instances.
    pub fn stands_for_symbols(&self) -> bool {
        self.symbols
    }

    /// Whether what this statement selects is drawn: it is not written in a
    /// top-level statement that says `quiet`, nor is that statement itself.
    pub fn is_drawn(&self) -> bool {
        let mut statement = self.written_parent();
        if self.quiet {
            return false;
        }
        while let Some(s) = statement {
            if s.quiet {
                return false;
            }
            statement = s.written_parent();
        }
        true
    }

    /// How this statement stands to its parent.
    pub fn kind(&self) -> &ChildKind {
        &self.kind
    }

    /// Whether this statement starts something: its words name a start, or
    /// it is written with `some` ([`role::starts`]).  A statement that
    /// starts is in its component's core.
    pub fn starts(&self) -> bool {
        role::starts(self.predicate.names_a_start(), &self.kind)
    }

    /// Whether this statement's words name a start -- a name, a glob, a
    /// source ([`role::names_a_start`]).  One that names nothing is
    /// derived from a neighbour, whatever its role.
    pub fn names_a_start(&self) -> bool {
        self.predicate.names_a_start()
    }

    /// The parent a drawn statement's line is drawn from; `None` for every
    /// other statement, whose parent is [`Hierarchy::parent`].
    pub fn drawn_from(&self) -> Option<Rc<Statement>> {
        match self.kind {
            ChildKind::Drawn(_) => self.written_parent(),
            ChildKind::Plain | ChildKind::Some | ChildKind::No => None,
        }
    }

    /// The statement whose braces this one is written in, whatever its
    /// kind: for showing the query as it was written.
    pub fn written_parent(&self) -> Option<Rc<Statement>> {
        self.parent.borrow().as_ref().and_then(|p| p.upgrade())
    }

    /// Whether the statement is written with `no` or lies in the braces of
    /// one, at any depth (`DECISIONS.md` §4j): it is part of a test, and
    /// nothing it finds is shown.
    pub(crate) fn is_under_no(&self) -> bool {
        matches!(self.kind(), ChildKind::No)
            || self.written_parent().is_some_and(|p| p.is_under_no())
    }

    /// The ways the result budget's sentence offers to narrow this statement
    /// ([`Narrowing`], one law): those that can still narrow it.  A kind of
    /// word it holds no setting of yet, by its own words or a `context`
    /// line's (a type word, `project(...)`; a `hide(...)` holding for it is
    /// its hiding's setting); fewer hops when a hop reaches it, that is when
    /// it is written in braces.
    pub fn ways_to_narrow(&self) -> Vec<Narrowing> {
        let command = &self.command;
        let holds_a = |kind: crate::verb::Kind| {
            command
                .predicate_terms()
                .iter()
                .any(|term| term.kinds().contains(&kind))
        };
        let hides = command
            .hiding_terms()
            .iter()
            .any(|term| matches!(term.hiding(), Some(crate::verb::Hiding::Hide { .. })));
        Narrowing::ALL
            .into_iter()
            .filter(|way| match way {
                Narrowing::TypeWord => !holds_a(crate::verb::Kind::Type),
                Narrowing::Hide => !hides,
                Narrowing::Project => !holds_a(crate::verb::Kind::Project),
                Narrowing::FewerHops => self.written_parent().is_some(),
            })
            .collect()
    }

    /// The statements written in this one's braces, whatever their kind.
    pub fn written_children(&self) -> StatementIter {
        self.scope().statements()
    }

    /// The record of the block this statement is written in.
    pub fn context(&self) -> &BlockContext {
        &self.context
    }

    /// The traversal marker written for this statement (`nested`,
    /// `unnest`, or the default), as written.  What it acts on is
    /// [`Self::listing_mode`].
    pub fn traversal_mode(&self) -> TraversalMode {
        self.mode
    }

    /// The marker as the engine reads it.  A MARKER DECIDES WHETHER FOLDED
    /// SYMBOLS TAKE PART IN AN UNNAMED STATEMENT (and, on an optional
    /// statement, with `nested`, that it lists one level), AND NEVER WHAT A
    /// RELATIONSHIP MEANS (roadmap units L3 and L4b, `DECISIONS.md` §4b).
    ///
    /// - On an optional statement it is the written one: `nested` lists the one
    ///   level next to the neighbour, `unnest` the folded symbols too.
    /// - On an unnamed statement in the core (one that lies between two
    ///   names, `file("x.c") { unnest func { "y" } }`) `unnest` is read as
    ///   written: folded symbols stay out by default and `unnest` brings them
    ///   in, as before L3.  `nested` there is the default: its lines mean
    ///   what their words mean at any depth (`has` is containment at any
    ///   depth), as L3 repaired.
    /// - On a statement that names a start every marker is the default: what
    ///   it finds is what its words find.
    pub fn listing_mode(&self) -> TraversalMode {
        match (self.get_state().role, self.mode) {
            (Role::Optional, mode) => mode,
            (Role::Required, TraversalMode::Unnest) if !self.names_a_start() => {
                TraversalMode::Unnest
            }
            (Role::Required, _) => TraversalMode::Unfolded,
        }
    }

    /// The edge expression between this statement and its parent: what the
    /// engine reads, through its row test.
    pub fn edge_expr(&self) -> &EdgeExpr {
        self.relationship().expr()
    }

    /// The same with the words that asked for it, for an answer that quotes
    /// them.
    pub fn relationship(&self) -> &Relationship {
        self.context.relationship().relationship()
    }

    pub fn command(&self) -> &Command {
        &self.command
    }

    /// The predicate this statement's command says, folded once.
    pub fn predicate(&self) -> &StatementPredicate {
        &self.predicate
    }

    pub fn scope(&self) -> Rc<dyn Scope> {
        self.scope.clone()
    }

    pub fn get_state_mut(&self) -> RefMut<'_, ExecutionState> {
        self.execution_state.borrow_mut()
    }

    pub fn get_state(&self) -> Ref<'_, ExecutionState> {
        self.execution_state.borrow()
    }

    /// This statement's selection, merged across its selectors.
    ///
    /// Returns an `Rc`: a single-selector statement — the common case, and the
    /// one where copying costs most, since a wide statement's neighbourhood
    /// families run to six figures of rows — hands out a refcount bump. Only a
    /// genuine multi-selector merge allocates, which is exactly what the old
    /// unconditional deep copy was buying. The final graph-assembly phase asks
    /// for the selection once per consumer while each consumer reads ONE field,
    /// so the copy was paid five times over per statement.
    ///
    /// Accumulation rule: a selector with no selection RESETS the accumulation
    /// (the statement is not ready) and a later selector with one starts it
    /// again — so [NameSel=Some, UserVerb=None] is None (not ready until
    /// UserVerb resolves), while [TypeSel(filter_only)=None, NameSel=Some] is
    /// Some. See
    /// [`crate::execution_context::SelectorRegistry::contributing_selections`].
    /// The largest `listing` any command in this query requests (via the
    /// `limits()` verb).  Used before execution to size the discovery-side
    /// edge fetch so the SQL never under-fetches for the most generous
    /// command; render then trims each node to its own listing.  `None` when
    /// no command sets one.
    pub fn max_listing_limit(&self) -> Option<usize> {
        let mut max: Option<usize> = None;
        let _ = crate::scope::visit::<_, ()>(self.scope(), &mut |stmt| {
            if let Some(v) = stmt.command().limits().listing {
                max = Some(max.map_or(v, |m| m.max(v)));
            }
            Ok(true)
        });
        max
    }

    pub fn get_selection(&self, ctx: &ExecutionContext) -> Option<Rc<Selection>> {
        let contributing = ctx
            .registry
            .contributing_selections(self.command().selectors())?;
        let (first, rest) = contributing.split_first()?;
        if rest.is_empty() {
            return Some(Rc::clone(first));
        }
        let mut merged = first.as_ref().clone();
        for sel in rest {
            merged.extend(sel.as_ref().clone());
        }
        Some(Rc::new(merged))
    }

    /// Check if this statement's selectors have been computed (added to registry).
    pub(crate) fn is_computed(&self, ctx: &ExecutionContext) -> bool {
        self.command()
            .selectors()
            .all(|s| ctx.registry.contains(&s.id()))
    }

    /// EACH TOP-LEVEL STATEMENT IS ANSWERED WHOLE BEFORE THE NEXT STARTS
    /// (unit C5), trees in source order: phases M, P and R, then its cores
    /// ([`compiled`]), its lone label uses ([`given::give_lone`]) and its
    /// optional statements from their neighbours' final rows ([`optional`]),
    /// all inside one iteration.  ONE
    /// materialisation per tree: nesting no longer sequences; `;` is the
    /// only time axis.
    ///
    /// - **Phase M (materialise, concurrent):** runs per tree — a
    ///   visibility snapshot is taken ONCE before any of the tree's
    ///   materialisations, every substatement is prepared sequentially
    ///   ([`prepare_materialise`]: label resolution + scopes, the `ctx`
    ///   reads), and the [`Command::materialise_layers`] calls then run
    ///   CONCURRENTLY against that same PRE-TREE snapshot: no command sees
    ///   a tree-mate's layers at materialise time (intra-tree chaining
    ///   does not exist), so the calls are independent by construction.
    ///   Outcomes are applied in substatement pre-order — completion order
    ///   is unobservable.  The tree's layers then enter visibility as ONE
    ///   materialisation, pushed after the batch; each command keeps its own
    ///   layers
    ///   (attribution by layer id is load-bearing for per-command
    ///   selections).  Tree-mates with IDENTICAL specs converge on the
    ///   same layer rows via the ON CONFLICT + 2-PC `populated` protocol
    ///   (see `Index::create_eph_layer`).
    ///
    ///   **Spine advance rule.**  Every selection-shard-bearing command's
    ///   selection shard parents on the PREVIOUS tree's tip (`tip` of the
    ///   pre-tree snapshot); a tree with ≥2 selection shards makes them
    ///   SIBLINGS — no intra-tree key chaining.  The tree's new tip is, per
    ///   root, the LAST layer of its materialisation in substatement
    ///   pre-order: the final layer-bearing substatement's selection shard,
    ///   or — under an empty pre-tree chain, where NO command materialises a
    ///   selection shard (first-materialisation elision, per command) — that
    ///   substatement's root shard.  This is deterministic: pre-order is
    ///   source order and each command's internal layer order is canonical
    ///   (roots ascending; root shard → layer shards → selection shard,
    ///   sorted by
    ///   [`index::db_diesel::Index::with_partitioned_layers`]), so the tip
    ///   is a pure function of the query text and the pre-tree chain —
    ///   nothing completion-order-dependent feeds it.  A single-selection-
    ///   shard tree parents and tips exactly like the old chained model.
    /// - **Phase P (probe, concurrent):** cardinality probes, each statement
    ///   once on its own words, under the tree-complete visibility — see
    ///   [`probe`] for the full contract.
    /// - **Phase R (read, concurrent):** every statement's selection +
    ///   neighbourhood queries run via [`Command::compute_selection`] under
    ///   the tree-complete visibility, overlapped with `join_all` and applied
    ///   in pre-order.  A nested layer creator's rows are therefore visible
    ///   to its ancestors' neighbourhood queries and vice versa — the
    ///   symmetry the composition model assumes (`search("a"){search("b")}`
    ///   composes because each side's Phase R sees the other's layer).
    ///
    /// Trees run sequentially, so cross-tree `@label` deps and layer chaining
    /// always see prior trees answered whole (the `PreSeedSibling` edges
    /// exist for the budget gate).  A `@label` always references a statement
    /// from an EARLIER tree (enforced at parse time by
    /// `build_dependency_graph`'s ordering rule), which has been answered by
    /// the time the referencing tree starts — so a layer's `@label` and a
    /// use `#label` both read the dependency's final selection, never a
    /// mid-phase one.  Nothing of a later tree is visible to an earlier
    /// one: its layers are not yet made when the earlier tree is answered.
    ///
    /// The compiler decides right after wave 0 of each tree how it reads
    /// its cores ([`compiled::TreePlan`]); their statements' own reads are
    /// not made, since the compiled read replaces them (unit A4c,
    /// [`compiled`]).
    async fn run_trees(
        &self,
        ctx: &mut ExecutionContext,
        cfg: &ControlFlowGraph,
        all_statements: &Vec<Rc<Statement>>,
    ) -> Result<(), pest::error::Error<Rule>> {
        let _span = tracing::info_span!("run_trees").entered();

        let top_level: Vec<Rc<Statement>> = self.scope().statements().collect();
        for (position, top) in top_level.into_iter().enumerate() {
            // The statement in progress (units N8, N11) when no read is in
            // flight: the tree's top-level statement, whose tree is answered
            // whole before the next.  A read in flight names its own.
            ctx.working_on(&top);
            let mut tree: Vec<Rc<Statement>> = vec![top.clone()];
            crate::scope::visit(top.scope(), &mut |s| -> Result<
                bool,
                pest::error::Error<Rule>,
            > {
                tree.push(s.clone());
                Ok(true)
            })?;

            // ---- Phase M: every materialisation runs against the PRE-TREE
            // snapshot (no intra-tree chaining; `has_chain` and the
            // eph-referencing guards evaluate against it — correct by
            // construction, since labels may only reference earlier trees).
            //
            // CONCURRENT since the calls are mutually independent: the
            // sequential prep pass below does every `ctx` read (label
            // resolution, parent scopes), then the materialise futures
            // overlap via `join_all` exactly like Phase R's reads.  No
            // explicit fan-out bound, matching Phase R: the DB pool
            // (bb8, default 10 connections) bounds concurrency — each
            // in-flight layer holds ONE connection, blocked hash-race
            // losers wait on a row lock whose winner already owns its
            // connection, and pool-queued tasks hold no locks, so
            // exhaustion queues rather than deadlocks.  Two tree-mates
            // with IDENTICAL specs race on the same `(root, hash)` rows;
            // `create_eph_layer`'s ON CONFLICT + 2-PC `populated`
            // protocol serialises them and the loser becomes a cache
            // hit on the SAME layer id.
            //
            // Results are applied strictly IN PRE-ORDER below, so
            // completion order is unobservable: keys, parents, tip,
            // activation order, and warnings order all follow
            // substatement pre-order. ----
            let pre_tree_eph = ctx.eph.clone();
            let prepared: Vec<PreparedMaterialise> = tree
                .iter()
                .map(|statement| prepare_materialise(ctx, statement))
                .collect();
            let futs = prepared.iter().map(|p| {
                issued_for(
                    Issuer {
                        statement: Some(statement_key(&p.statement)),
                        step: Step::Materialise,
                    },
                    p.statement.command().materialise_layers(
                        p.statement.predicate(),
                        cfg,
                        &pre_tree_eph,
                        &p.resolved,
                        &p.parent_scope,
                    ),
                )
            });
            let results = futures::future::join_all(futs).await;
            // Check all results before applying any — avoid partial ctx
            // mutation on error (same contract as Phase R).  `join_all`
            // drives every future to completion, so no sibling's layer
            // transaction is cancelled mid-populate by another's error.
            let outcomes = results
                .into_iter()
                .collect::<Result<Vec<_>, pest::error::Error<Rule>>>()?;
            let mut staged: Vec<Staged> = Vec::with_capacity(tree.len());
            for (p, outcome) in prepared.into_iter().zip(outcomes) {
                ctx.layer_activations
                    .extend(outcome.activations.iter().copied());
                staged.push(Staged {
                    statement: p.statement,
                    layer_ids: outcome.layer_ids,
                    layers: outcome.layers,
                    warnings: outcome.warnings,
                });
            }

            // The layers each statement made, for the read that gives a
            // materialised source its layers' rows in a compiled core (unit
            // C3, [`given`]), and for the reference evaluator, which reads a
            // statement's layers' rows by them (unit L1).
            for m in staged
                .iter()
                .filter(|m| m.statement.command().has_layer_spec())
            {
                ctx.compiled
                    .layers_made
                    .insert(statement_key(&m.statement), m.layer_ids.clone());
                // A layer whose read stopped at its limit says so: its rows
                // are a lower bound.
                if m.warnings
                    .iter()
                    .any(|w| w.kind == DiagnosticKind::Truncation)
                {
                    ctx.compiled.layers_cut.insert(statement_key(&m.statement));
                }
            }

            // The tree's layers enter visibility as ONE materialisation:
            // substatement pre-order, each command's layers in their canonical
            // internal order — making the last layer per root the tree's new
            // tip (see the spine advance rule in the doc comment above).
            let tree_materialisation: Vec<(i64, i64)> = staged
                .iter()
                .flat_map(|s| s.layers.iter().copied())
                .collect();
            if !tree_materialisation.is_empty() {
                ctx.eph.push_materialisation(&tree_materialisation);
            }

            // ---- The set steps (unit ST1b): each set statement's operands
            // are read and combined into its source test, before its tree is
            // probed and placed: its labels are earlier trees', answered
            // whole, and its layers are made. ----
            set_value::compute_tree(ctx, cfg, &tree).await?;

            // ---- Phase P: cardinality probes, concurrent, under
            // tree-complete visibility (see `probe`). ----
            let statements: Vec<Rc<Statement>> =
                staged.iter().map(|s| s.statement.clone()).collect();
            probe::wave_zero(ctx, cfg, &statements).await?;
            // Which cores of this tree the compiler reads and how, decided
            // from wave 0, which is all the plan reads.
            // Its root chosen with the count reads where the direction of a
            // core is in doubt (unit A4d, [`compiled::count_walks`]).
            // A label use in a core the compiler takes is given its labels'
            // rows first, the operand read placed `stage=before` (unit C1,
            // [`given`]): the plan counts them and the core binds them.  A
            // materialised source has its layers' rows read there too (unit
            // C3): given the same way when few, read by the core's read by
            // its layers when many.
            given::give_before_placement(ctx, cfg, all_statements, self, position).await?;
            compiled::count_walks(ctx, cfg, all_statements, self, position).await?;
            let plan = compiled::Plan::of(all_statements, self, ctx);
            // Kept for `askl explain`, which prints the placement made.
            ctx.compiled
                .placements
                .push((position, plan.placed.clone()));
            let tree_plan = compiled::TreePlan::decide(
                plan,
                all_statements,
                position,
                &ctx.compiled.given,
                &ctx.compiled.layered,
            );
            let compiled_here: HashSet<usize> = tree_plan.compiled(all_statements);

            // ---- Phase R: concurrent reads under tree-complete
            // visibility. ----
            struct PendingRead<'a> {
                statement: Rc<Statement>,
                future: Pin<
                    Box<dyn Future<Output = Result<ComputeResult, pest::error::Error<Rule>>> + 'a>,
                >,
            }
            let mut pending: Vec<PendingRead<'_>> = Vec::new();
            for m in staged {
                let (layer_ids, warnings) = (m.layer_ids, m.warnings);
                // A set statement is given its rows by its source test
                // ([`set_value`], [`given`]): no own read.  What its layers
                // said (a `search` cut at its limit) is its own.
                if set_value::is_set_statement(&m.statement) {
                    m.statement.get_state_mut().warnings.extend(warnings);
                    continue;
                }
                // A statement of a compiled core: the compiled read gives its
                // rows, and what its own read would have said is said from
                // wave 0 ([`compiled::own_words_matched`]).  Its own read is
                // made only when that cannot tell.
                if compiled_here.contains(&statement_key(&m.statement)) {
                    if let Some(matched) = compiled::own_words_matched(ctx, &m.statement) {
                        let eph = ctx.eph.clone();
                        let stmt = m.statement.clone();
                        let issuer = Issuer {
                            statement: Some(statement_key(&stmt)),
                            step: Step::Read,
                        };
                        pending.push(PendingRead {
                            statement: m.statement,
                            future: Box::pin(issued_for(issuer, async move {
                                stmt.command()
                                    .own_read_notices(
                                        stmt.predicate(),
                                        cfg,
                                        &eph,
                                        matched,
                                        warnings,
                                    )
                                    .await
                            })),
                        });
                        continue;
                    }
                }
                // A statement under `no` is read only as the test of its
                // parent's read (unit NO2): never by itself.
                if m.statement.is_under_no() {
                    continue;
                }
                let (eph, parent_scope, children_scope, demands, bound) =
                    stage_read(ctx, &m.statement);
                let probe_ids = ctx.probes.resolved(statement_key(&m.statement)).cloned();
                // A capped probe made the symbols step of the own read when
                // it counted to the read cap (unit U2b).
                let probe_kept = (index::db_diesel::SymbolCap::of_probe(ctx.probe_cap)
                    == index::db_diesel::SymbolCap::of(&ctx.eph))
                .then(|| ctx.probes.kept(statement_key(&m.statement)).cloned())
                .flatten();
                let stmt = m.statement.clone();
                let issuer = Issuer {
                    statement: Some(statement_key(&stmt)),
                    step: Step::Read,
                };
                pending.push(PendingRead {
                    statement: m.statement,
                    future: Box::pin(issued_for(issuer, async move {
                        stmt.command()
                            .compute_selection(
                                stmt.predicate(),
                                cfg,
                                parent_scope,
                                children_scope,
                                demands,
                                bound,
                                &eph,
                                &layer_ids,
                                warnings,
                                probe_ids,
                                probe_kept,
                            )
                            .await
                    })),
                });
            }
            let (stmts, futs): (Vec<_>, Vec<_>) =
                pending.into_iter().map(|p| (p.statement, p.future)).unzip();
            let results = futures::future::join_all(futs).await;
            // Check all results before applying any — avoid partial ctx
            // mutation on error.
            let computed: Result<Vec<_>, _> = stmts
                .into_iter()
                .zip(results)
                .map(|(stmt, r)| r.map(|cr| (stmt, cr)))
                .collect();
            for (stmt, cr) in computed? {
                cr.apply(ctx, &stmt);
            }

            // ---- The core and the optional statements: the tree is
            // answered whole here, before the next one starts, so a later
            // tree's labels (its layers' `@x`, its uses `#x`) read the final
            // rows.  Its cores are read first ([`compiled::compile_tree`]);
            // a label use in no core is then given its labels' rows
            // ([`given::give_lone`]). ----
            compiled::compile_tree(ctx, cfg, all_statements, self, &tree_plan).await?;
            given::give_lone(ctx, cfg, &tree).await?;
            // AN OPTIONAL STATEMENT IS READ FROM ITS NEIGHBOUR'S FINAL ROWS
            // (unit O1b): last, once every core of the tree is final,
            // outward, as placed.
            optional::read_optional_statements(ctx, cfg, all_statements, &tree_plan.plan, position)
                .await?;
        }
        Ok(())
    }

    pub(crate) fn build_dependency_graph(
        &self,
        labeled_statements_map: &LabeledStatements,
    ) -> Result<(), pest::error::Error<Rule>> {
        let _span = tracing::debug_span!("build_dependency_graph").entered();

        // Map every statement to the source-order index of its top-level
        // tree.  `build_dependency_graph` uses it to enforce the label
        // ordering rule: a `@label` may only reference a label defined by
        // an EARLIER top-level statement.
        let top_level: Vec<Rc<Statement>> = self.scope().statements().collect();
        let mut tree_of: HashMap<*const Statement, usize> = HashMap::new();
        for (i, top) in top_level.iter().enumerate() {
            tree_of.insert(Rc::as_ptr(top), i);
            crate::scope::visit(top.scope(), &mut |s| -> Result<
                bool,
                pest::error::Error<Rule>,
            > {
                tree_of.insert(Rc::as_ptr(&s), i);
                Ok(true)
            })?;
        }

        crate::scope::visit(self.scope(), &mut |statement| -> Result<
            bool,
            pest::error::Error<Rule>,
        > {
            build_dependency_graph(statement, &labeled_statements_map, &tree_of)?;
            Ok(true)
        })?;

        // Top-level sibling-ordering edges.
        //
        // Execution order no longer depends on these: trees run
        // sequentially and each tree's layers land as ONE materialisation, so
        // ordering is structural.  Their reader is the budget gate in
        // `stage_read` (`PreSeedSibling` is the one dependent role with no
        // data flow, so it does NOT clear the budget).
        //
        // Construction: each top-level statement links to the most
        // recent layer-creating top-level statement before it — O(N)
        // edges, none between layer-free statements.  Nested siblings
        // rely on Parent/Child edges, and a nested layer's `@label`
        // refs point at earlier trees (parse-enforced); a nested
        // `loc(...) ; loc(...)` pair does NOT get a Sibling edge.
        let mut last_layer_creator: Option<usize> = None;
        for j in 0..top_level.len() {
            if let Some(i) = last_layer_creator {
                let s_i = &top_level[i];
                let s_j = &top_level[j];
                s_i.get_state_mut().dependents.push(StatementDependent::new(
                    s_j.clone(),
                    DependencyRole::PreSeedSibling,
                ));
                s_j.get_state_mut()
                    .dependencies
                    .push(StatementDependency::new(
                        s_i.clone(),
                        DependencyRole::PreSeedSibling,
                    ));
            }
            if top_level[j].command().has_layer_spec() {
                last_layer_creator = Some(j);
            }
        }
        Ok(())
    }

    /// Give every statement its role (decision 7, [`role`]): the core of
    /// each top-level statement, and the optional statements around it.  The
    /// records are read off the statement tree ([`core_records`]); the roles
    /// are a pure function of them ([`role::roles`]).
    pub(crate) fn mark_roles(&self, statements: &[Rc<Statement>]) {
        let _span = tracing::debug_span!("mark_roles").entered();
        let roles = role::roles(&core_records(statements));
        for (s, role) in statements.iter().zip(roles) {
            s.get_state_mut().role = role;
        }
    }

    async fn compute_nodes(
        &self,
        ctx: &mut ExecutionContext,
        cfg: &ControlFlowGraph,
    ) -> Result<Vec<Rc<Statement>>, pest::error::Error<Rule>> {
        // The dependency graph, the top-level refusal and the roles, built
        // once, by the one function that builds the IR from the parse
        // (`plan::build::of_query`).  The IR it returns is kept for the
        // explanation, which prints it as the IR part; the compiled cores
        // (`compiled::Plan::of`) build it again from the same statement
        // records.
        let (statements, ir, _) = crate::plan::build::of_query(self)?;
        ctx.ir = Some(ir);
        // NOT RUN YET (the residue of unit ST1a's refusal; unit ST1b runs
        // the rest, [`set_value`]): a query that passed every refusal of the
        // language is refused here, after the IR is built (so `explain`
        // prints it), at the words it is about.
        if let Some((at, message)) = not_run_yet(&statements) {
            return Err(pest::error::Error::new_from_span(
                pest::error::ErrorVariant::CustomError { message },
                at.as_pest_span(),
            ));
        }
        // The statements the reads in flight name (unit N11).
        ctx.progress().know(&statements);

        // Each top-level statement answered whole, in the order written.
        // `run_trees` resolves `@label` references via the `PreSeedLabel`
        // edges installed above — each dependency lives in an earlier tree,
        // answered whole, so its final selection is simply read.
        self.run_trees(ctx, cfg, &statements).await?;
        // The trees are answered; the rest is for the whole query (N8).
        ctx.working_on_the_whole_query();

        // EVERY READ IS CHECKED AGAINST ITS ESTIMATE (unit E6): a measured
        // or bound size the executed read exceeded is a false claim of the
        // estimator (law 2 or 3), so every query a debug build answers, the
        // whole test suite, gates them.  Only a check: nothing it finds
        // reaches the answer, and a release build does not run it.
        #[cfg(debug_assertions)]
        {
            let violations = crate::explain::estimate_violations(&statements, ctx);
            assert!(
                violations.is_empty(),
                "an estimate is contradicted by what its read kept:\n{}",
                violations.join("\n")
            );
        }

        Ok(statements)
    }

    /// Gather all warnings from the statement and its scope, collapsing
    /// span-overlapping ones to a single warning per region (keeps the
    /// earliest by start position). Dedup is **kind-aware**: a bare `Note`
    /// must not shadow a `NoMatch` at the same/overlapping span, since the
    /// `NoMatch` carries the enriched suggestions/`name_exists` — so a
    /// `NoMatch` always wins over an overlapping `Note`.
    pub fn gather_warnings(&self, statements: &Vec<Rc<Statement>>) -> Vec<Diagnostic> {
        let mut all_warnings = vec![];
        // What a statement under `no` would say of itself is unit NO3's
        // ([`notices::spoken_of`]).
        for statement in statements.iter().filter(|s| notices::spoken_of(s)) {
            let state = statement.get_state();
            all_warnings.extend(state.warnings.clone());
        }

        // Order by start; among equal starts, NoMatch before Note so it is the
        // one kept when spans coincide.  Truncation and left-out warnings sort
        // after them and are EXEMPT from the overlap-collapse below.
        let kind_rank = |d: &Diagnostic| match d.kind {
            DiagnosticKind::NoMatch => 0u8,
            DiagnosticKind::Note => 1u8,
            DiagnosticKind::Truncation => 2u8,
            DiagnosticKind::LeftOut => 3u8,
            DiagnosticKind::PassedOver => 4u8,
            DiagnosticKind::Budget => 5u8,
        };
        all_warnings.sort_by_key(|d| (d.start(), kind_rank(d)));

        let mut filtered: Vec<Diagnostic> = vec![];
        for warning in all_warnings {
            // Truncation must always surface: it is never dropped by the
            // overlap-collapse and never displaces/gets displaced.  Truncation
            // is acceptable, hidden truncation is not.  The same goes for an
            // optional statement that left folded symbols out.
            if warning.kind.always_surfaces() {
                filtered.push(warning);
                continue;
            }
            if let Some(last) = filtered.iter().rev().find(|d| !d.kind.always_surfaces()) {
                if last.end() >= warning.start() {
                    // Overlaps the previous kept warning. A NoMatch may still
                    // displace a kept Note (it carries the useful payload);
                    // otherwise drop the overlapping warning.
                    if warning.kind == DiagnosticKind::NoMatch && last.kind == DiagnosticKind::Note
                    {
                        let idx = filtered
                            .iter()
                            .rposition(|d| !d.kind.always_surfaces())
                            .unwrap();
                        filtered[idx] = warning;
                    }
                    continue;
                }
            }
            filtered.push(warning);
        }

        filtered
    }

    /// Collect reference edges between all selected symbols.
    ///
    /// Four sources of edges, drawn in this order by one function
    /// ([`draw_references`]), each producing [`DrawnReference`]s:
    /// 1. **Drawn lines**: from the parent of each statement written with
    ///    `forced` to that statement ([`drawn::drawn_references`]).  Not in
    ///    the index; the query draws them.
    /// 2. **Explicit child edges**: from scoped children in Selection, and,
    /// 3. **explicit parent edges**: from scoped parents, statement by
    ///    statement (a statement's children, then its parents).
    /// 4. **Implicit edges**: discovered via DB query between all of
    ///    `shown_nodes`.
    ///
    /// `shown_nodes` is the instances of the symbols the answer shows
    /// ([`Shown`]), not every instance of the answer: edges are read among
    /// the shown nodes, and the per-node `edge_cap` counts references to
    /// shown nodes only.
    ///
    /// Deduplication key: (from_instance_id, to_symbol_id, occurrence); the
    /// first source to draw a key decides its edge.
    ///
    /// What each reference SAYS about its target (see `index::roles`) is
    /// recorded per symbol pair before that deduplication, so a reference
    /// whose occurrence was already drawn from another source still adds what
    /// it states.
    /// Returns the reference edges among the answer's nodes and, second, the
    /// SYMBOLS whose implicit out-edge list hit the per-node `edge_cap`
    /// (assembly capping: paginable via fetch-more, never a warning).
    async fn collect_ref_edges(
        statements: &[Rc<Statement>],
        ctx: &ExecutionContext,
        shown_nodes: &HashSet<SymbolInstanceId>,
        index: &index::db_diesel::Index,
    ) -> (EdgeList, Vec<SymbolId>, Vec<Diagnostic>) {
        let _span = tracing::debug_span!("collect_ref_edges").entered();
        let mut all_references = EdgeList::new();
        // Dedup key: (from_instance_id, to_symbol_id, occurrence)
        // Instance-level on from side prevents suppressing edges between different
        // source instances of the same symbol. Symbol-level on to side deduplicates
        // when the target symbol has multiple selected instances (e.g., definition
        // + declaration of f), since a single reference should produce one edge.
        let mut seen_edges: HashSet<(SymbolInstanceId, SymbolId, Occurrence)> = HashSet::new();

        let selections: Vec<Rc<Selection>> = statements
            .iter()
            .filter_map(|statement| statement.get_selection(ctx))
            .collect();
        let in_answer = |from: i64, to: i64| {
            shown_nodes.contains(&SymbolInstanceId::new(from))
                && shown_nodes.contains(&SymbolInstanceId::new(to))
        };

        // 1. Drawn lines, from the parent of each forced statement that is
        // itself drawn (not in a quiet statement's tree).
        let drawn_statements: Vec<Rc<Statement>> = statements
            .iter()
            .filter(|s| s.is_drawn())
            .cloned()
            .collect();
        let drawn = drawn::drawn_references(&drawn_statements, ctx);
        // 2 and 3. Explicit edges, from Selection.children and
        // Selection.parents, statement by statement
        let explicit = selections.iter().flat_map(|selection| {
            let children = selection
                .children
                .iter()
                .filter(|child| in_answer(child.from_instance.id, child.symbol_instance.id))
                .map(child_reference);
            let parents = selection
                .parents
                .iter()
                .filter(|parent| in_answer(parent.from_instance.id, parent.to_instance.id))
                .map(parent_reference);
            children.chain(parents)
        });
        draw_references(
            &mut all_references,
            &mut seen_edges,
            drawn.into_iter().chain(explicit),
        );

        // 4. Discover implicit edges via DB query
        // Build instance→(symbol_id, instance_id) lookup for mapping DB results to nodes.
        let mut instance_to_node: HashMap<i64, (SymbolId, SymbolInstanceId)> = HashMap::new();
        for sel in &selections {
            for node in &sel.nodes {
                let inst_id = SymbolInstanceId::new(node.symbol_instance.id);
                if shown_nodes.contains(&inst_id) {
                    instance_to_node.insert(
                        node.symbol_instance.id,
                        (SymbolId::new(node.symbol.id), inst_id),
                    );
                }
            }
        }

        // Canonical order: shown_nodes is a HashSet with random iteration
        // order, and these ids become rendered binds in the SQL-cache key
        // for find_edges_between.
        let shown_ids = index::db_diesel::canonical_ids(shown_nodes.iter().copied());
        // E1/F2: `truncated_instances` names the source instances whose
        // out-edge list hit the per-node cap.  Mapped to SYMBOLS below (the
        // client's fetch-more request is symbol-keyed) and surfaced on the
        // response as `edges_truncated`.
        let mut edges_truncated: Vec<SymbolId> = Vec::new();
        let mut edge_warnings: Vec<Diagnostic> = Vec::new();
        match index.find_edges_between(&shown_ids, &ctx.eph).await {
            Err(err) => {
                // An edge-discovery failure used to be swallowed silently,
                // rendering a graph with zero implicit edges and no hint why.
                edge_warnings.push(Diagnostic::truncation(
                    crate::span::Span::synthetic("edges"),
                    format!("edge discovery failed: {err}; reference edges may be missing"),
                ));
            }
            Ok((implicit_edges, truncated_instances)) => {
                for inst_id in truncated_instances {
                    if let Some((sym, _)) = instance_to_node.get(&inst_id.get()) {
                        edges_truncated.push(sym.clone());
                    }
                }
                edges_truncated.sort_unstable_by_key(|s| s.0);
                edges_truncated.dedup();
                let implicit = implicit_edges
                    .iter()
                    .filter_map(|edge| implicit_reference(edge, &instance_to_node));
                draw_references(&mut all_references, &mut seen_edges, implicit);
            }
        }

        (all_references, edges_truncated, edge_warnings)
    }

    /// Containment edges of the answer (unit U5): from a shown row to a shown
    /// SYMBOL.  `shown_nodes` are the shown rows (the instances of the symbols
    /// the answer shows, [`Shown`]).
    ///
    /// A `has` line pairs a parent thing with a child symbol, so an edge is
    /// drawn when a shown row holds, in its interval, a visible instance of a
    /// shown symbol: any instance of it, one of the shown rows or not.  That
    /// instance is the edge's WITNESS.  `fs.h { has func("vfs_read") {
    /// "rw_verify_area" } }` keeps `vfs_read`'s definition, which its braces
    /// hold of, and the header holds the declaration: the edge from the
    /// header to `vfs_read` is witnessed by the declaration.
    ///
    /// Asks the index for these pairs ([`index::db_diesel::Index::
    /// find_has_edges_between`]) rather than reading each statement's
    /// `has_parents`/`has_children` families: those are sized by the
    /// neighbourhood, not the answer (bare `mod("amdgpu")` walked 178,807 of
    /// them to emit **zero** has-edges).
    ///
    /// THE TIE-BREAK: each held instance gets one edge, to the tightest shown
    /// row that holds it.  The unit is the instance, not the symbol: a
    /// function declared in a shown header and defined in a shown source file
    /// is held by both, and each holds it (two edges); a function held by a
    /// shown file in a shown directory is held by the file, not the directory
    /// (`dir { has file { has func } }`: dir -> file -> func).  The rank is
    /// an explicit total order (span, then how many held instances the
    /// container holds, then id), so the same query gives the same graph.
    async fn collect_has_edges(
        ctx: &ExecutionContext,
        shown: &Shown,
        shown_nodes: &HashSet<SymbolInstanceId>,
        index: &index::db_diesel::Index,
    ) -> anyhow::Result<HasEdgeList> {
        let _span = tracing::debug_span!("collect_has_edges").entered();

        // Canonical order: `shown_nodes` is a HashSet with random iteration
        // order, and these ids become rendered binds in the SQL-cache key.
        let shown_ids = index::db_diesel::canonical_ids(shown_nodes.iter().copied());
        // Propagated, not swallowed: this call is where a layer-isolation
        // breach bails, and returning an empty list there would hand back a
        // plausible answer that merely has no containment in it.
        let pairs = index.find_has_edges_between(&shown_ids, &ctx.eph).await?;

        // Binding both ends in SQL is what makes this cheap; this check is
        // what makes it CORRECT.  They are deliberately not the same
        // mechanism: a graph must never name a node the answer does not
        // contain, and that must not depend on a query staying right.  The
        // parent is a shown row; the child is a shown symbol, held through
        // its witness.
        let pairs: Vec<_> = pairs
            .into_iter()
            .filter(|pair| {
                shown_nodes.contains(&SymbolInstanceId::new(pair.parent_instance))
                    && shown.contains(pair.child_symbol)
            })
            .collect();

        // How many held instances each container holds: the second key of
        // the rank below.  Two containers that hold one instance are nested
        // (or have one interval), and the outer one holds the inner one and
        // everything in it, so it counts more whatever else is counted.
        let mut children_of: HashMap<i64, usize> = HashMap::new();
        for pair in &pairs {
            *children_of.entry(pair.parent_instance).or_insert(0) += 1;
        }

        // held instance -> (edge, rank) where rank orders containers by how
        // tightly they constrain it.
        let mut best_per_child: HashMap<SymbolInstanceId, (HasEdge, (i64, usize, i64))> =
            HashMap::new();
        for pair in pairs {
            let parent_id = SymbolInstanceId::new(pair.parent_instance);
            let child_id = SymbolInstanceId::new(pair.child_instance);
            let parent_span = range_bounds_to_offsets(&pair.parent_offset_range)
                .map(|(start, end)| (end - start) as i64)
                .unwrap_or(i64::MAX);
            let edge = HasEdge {
                parent: SymbolId::new(pair.parent_symbol),
                child: SymbolId::new(pair.child_symbol),
                parent_instance: parent_id,
                child_instance: child_id,
            };
            // Rank a container by how much it constrains this instance:
            //   1. byte extent — a tighter range admits less;
            //   2. how many held instances it holds — with equal extent, the
            //      container holding fewer pins the instance down more (and
            //      is itself held by the roomier ones);
            //   3. instance id, purely so the result is reproducible.
            //
            // Neither the container's TYPE nor its nesting in the query
            // appears here on purpose. At this point there is only a graph;
            // "a file is tighter than a module" is a fact about this answer's
            // containment, not a rule to hardcode — and reading it off the
            // data gets `dir`/`file`/`module` right without knowing what
            // those are.
            let rank = (
                parent_span,
                children_of
                    .get(&pair.parent_instance)
                    .copied()
                    .unwrap_or(usize::MAX),
                pair.parent_instance,
            );
            best_per_child
                .entry(child_id)
                .and_modify(|(best_edge, best_rank)| {
                    if rank < *best_rank {
                        *best_edge = edge.clone();
                        *best_rank = rank;
                    }
                })
                .or_insert((edge, rank));
        }

        let mut result = HasEdgeList::new();
        for (_, (edge, _)) in best_per_child {
            result.add(edge);
        }
        Ok(result)
    }

    /// Execute the query whose root this is.
    ///
    /// The future is boxed here, where it is made: its state is several KiB,
    /// and a caller that made it would carry it, in a debug build, in the
    /// frame of each poll of its own, up to the server's handler or the
    /// tests' runtime (all_tests's `a_query_at_the_nesting_limit_runs`).
    ///
    /// The reads in flight are recorded in the context's progress while it
    /// runs (unit N11, [`crate::execution_context::Progress`]).
    pub fn execute<'a>(
        &'a self,
        ctx: &'a mut ExecutionContext,
        cfg: &'a ControlFlowGraph,
    ) -> Pin<Box<dyn Future<Output = Result<ExecutionResult, pest::error::Error<Rule>>> + 'a>> {
        let progress = ctx.progress();
        Box::pin(progress.reads().scope(self.execute_here(ctx, cfg)))
    }

    async fn execute_here(
        &self,
        ctx: &mut ExecutionContext,
        cfg: &ControlFlowGraph,
    ) -> Result<ExecutionResult, pest::error::Error<Rule>> {
        let statements = self.compute_nodes(ctx, cfg).await?;

        let mut warnings = self.gather_warnings(&statements);
        // A name under `no` that matched nothing (unit NO3), before the
        // spellings that find something are looked up for it.
        warnings.extend(notices::not_tested::matched_nothing(&statements, ctx));
        let for_notices = Issuer {
            statement: None,
            step: Step::Notices,
        };
        let hiding = issued_for(for_notices, notices::hiding_notices(&statements, ctx, cfg)).await;
        let typed: Vec<TypedStatement> = statements.iter().map(|s| TypedStatement::of(s)).collect();
        issued_for(
            for_notices,
            enrich_no_match_suggestions(&mut warnings, &hiding.emptied, &typed, ctx, cfg),
        )
        .await;
        let edge_notices = issued_for(for_notices, notices::notices(&statements, ctx, cfg)).await;
        warnings.extend(edge_notices.said);
        warnings.extend(hiding.said);
        // An optional statement that found nothing says so where no notice
        // above says why (unit N5).
        let hidden: Vec<(usize, usize)> = hiding
            .emptied
            .iter()
            .chain(hiding.undecided.iter())
            .copied()
            .collect();
        warnings.extend(optional::found_nothing_notes(
            &statements,
            ctx,
            &edge_notices.edges,
            &hidden,
        ));

        let _collect_results = tracing::debug_span!("collect_results").entered();
        let mut node_map: HashMap<i64, index::db_diesel::SelectionNode> = HashMap::new();
        // A quiet statement's tree is computed and not drawn: what it
        // selects is in the answer only where a drawn statement selects it
        // too.  Its warnings stand (above): they are about what it computed.
        for statement in statements.iter().filter(|s| s.is_drawn()) {
            if let Some(selection) = statement.get_selection(ctx) {
                let span = statement.command.place();
                let limits = statement.command.limits();
                let stmt_info = index::db_diesel::QueryStatementRange {
                    start: span.start(),
                    end: span.end(),
                    text: span.as_pest_span().as_str().to_string(),
                    symbols_limit: limits.symbols,
                    listing_limit: limits.listing,
                };
                for node in &selection.nodes {
                    // Clone only on the vacant path: a node selected by two
                    // `;` statements is the common case, and there only its
                    // provenance is read out of the copy.
                    match node_map.entry(node.symbol_instance.id) {
                        std::collections::hash_map::Entry::Occupied(mut existing) => {
                            existing.get_mut().query_statements.push(stmt_info.clone());
                        }
                        std::collections::hash_map::Entry::Vacant(slot) => {
                            let mut node = node.clone();
                            node.query_statements.push(stmt_info.clone());
                            slot.insert(node);
                        }
                    }
                }
            }
        }

        // What the answer shows, decided once, here: at most the symbol cap
        // of each statement ([`Shown`]).  The edges are read among the
        // instances of the shown symbols only, and the response assembly
        // ships the same symbols.  An edge with a hidden end was never
        // shipped, so reading among the shown instances loses no edge; it
        // keeps a source's window of `edge_cap` references from filling with
        // references to symbols that are not shown.
        let shown = Shown::of(node_map.values(), ctx.symbol_cap);
        // Each statement the cap cut says so at its words, with its own
        // counts ([`Diagnostic::budget`]); its count is a lower bound when a
        // limit cut a read of the statements of ITS top-level statement.  An
        // earlier statement's cut (a `quiet` label's, whose notice stays in
        // the answer) reaches it only through what it was given, which says
        // so in its own rows (unit ST2: a step that decided every row it
        // holds is whole beside a cut label).
        let truncations: Vec<(usize, usize)> = warnings
            .iter()
            .filter(|w| w.kind == DiagnosticKind::Truncation)
            .map(|w| (w.span.start(), w.span.end()))
            .collect();
        for cut in shown.cuts() {
            let statement = statements.iter().filter(|s| s.is_drawn()).find(|s| {
                let span = s.command.place();
                (span.start(), span.end()) == (cut.start, cut.end)
            });
            if let Some(statement) = statement {
                let mut top = statement.clone();
                while let Some(p) = top.written_parent() {
                    top = p;
                }
                let tree = top.command().span();
                let at_least = statement
                    .get_selection(ctx)
                    .is_some_and(|s| s.cut() || s.not_every_instance_read())
                    || truncations
                        .iter()
                        .any(|&(a, b)| tree.start() <= a && b <= tree.end());
                warnings.push(Diagnostic::budget(
                    statement.command.place().clone(),
                    &statement.command.name(),
                    cut.shown,
                    cut.total,
                    at_least,
                    &statement.ways_to_narrow(),
                ));
            }
        }
        let shown_nodes = HashSet::<SymbolInstanceId>::from_iter(
            node_map
                .values()
                .filter(|node| shown.contains(node.symbol.id))
                .map(|node| SymbolInstanceId::new(node.symbol_instance.id)),
        );

        let for_answer = Issuer {
            statement: None,
            step: Step::Answer,
        };
        let (ref_edges, edges_truncated, edge_warnings) = issued_for(
            for_answer,
            Self::collect_ref_edges(&statements, ctx, &shown_nodes, &cfg.index),
        )
        .await;
        warnings.extend(edge_warnings);
        let has_edges = issued_for(
            for_answer,
            Self::collect_has_edges(ctx, &shown, &shown_nodes, &cfg.index),
        )
        .await
        .map_err(|e| self.command.failed(e.to_string()))?;

        // A NODE LISTS THE INSTANCES ITS STATEMENTS KEPT AND THE COMMENTS OF
        // ITS SYMBOL (unit BC; `DECISIONS.md` §4j, working choice 2).  A
        // comment is never asked by itself; it is kept with its symbol
        // whenever one of the symbol's instances is, so that the body view
        // (comment and definition, stitched) and a client's comment section
        // have it however the symbol was kept.  It is added here, to the
        // answer, after every statement, cap and edge read: it is no
        // statement's row (it names none), so labels, set steps, caps and
        // budgets never see it, and it owns no line, so no edge is lost by
        // reading it last.  A comment a statement kept already is not added
        // again.
        let shown_symbols: Vec<SymbolId> = shown.symbols().iter().map(|s| SymbolId(*s)).collect();
        let comments = issued_for(for_answer, cfg.index.comments_of(&shown_symbols, &ctx.eph))
            .await
            .map_err(|e| self.command.failed(e.to_string()))?;
        for comment in comments.nodes {
            node_map
                .entry(comment.symbol_instance.id)
                .or_insert(comment);
        }

        Ok(ExecutionResult::new(
            NodeList(node_map.into_values().collect()),
            ref_edges,
            has_edges,
            warnings,
            edges_truncated,
            shown,
            comments.cut,
        ))
    }
}

/// One reference the answer draws as an edge: its two ends, where it is
/// written, and what it states about its target.  Every source of the
/// answer's reference edges produces these ([`Statement::collect_ref_edges`]).
struct DrawnReference {
    from: SymbolNodeId,
    to: SymbolNodeId,
    occurrence: Occurrence,
    stated: Stated,
}

/// Draw `references` into `edges`, in order.  What each states is recorded
/// for its symbol pair whether or not it is drawn; an occurrence already drawn
/// from the same source instance to the same target symbol is not drawn
/// again, so the first one drawn decides the edge.
fn draw_references(
    edges: &mut EdgeList,
    seen: &mut HashSet<(SymbolInstanceId, SymbolId, Occurrence)>,
    references: impl Iterator<Item = DrawnReference>,
) {
    for reference in references {
        edges.state(
            reference.from.symbol_id.clone(),
            reference.to.symbol_id.clone(),
            reference.stated,
        );
        let edge_key = (
            reference.from.instance_id,
            reference.to.symbol_id.clone(),
            reference.occurrence.clone(),
        );
        if !seen.insert(edge_key) {
            continue;
        }
        edges.add_reference(reference.from, reference.to, Some(reference.occurrence));
    }
}

/// The reference of a parent row: from the parent instance to the selected
/// one.
fn parent_reference(parent: &ParentReference) -> DrawnReference {
    DrawnReference {
        from: SymbolNodeId {
            symbol_id: SymbolId::new(parent.from_instance.symbol),
            instance_id: SymbolInstanceId::new(parent.from_instance.id),
        },
        to: SymbolNodeId {
            symbol_id: SymbolId::new(parent.to_symbol.id),
            instance_id: SymbolInstanceId::new(parent.to_instance.id),
        },
        occurrence: Occurrence {
            file: parent.from_instance.object_id.into(),
            offset_range: range_bounds_to_offsets(&parent.symbol_ref.from_offset_range).unwrap(),
        },
        stated: Stated::of(parent.symbol_ref.roles, parent.symbol_ref.relation),
    }
}

/// The reference of a child row: from the selected instance to the child.
fn child_reference(child: &ChildReference) -> DrawnReference {
    DrawnReference {
        from: SymbolNodeId {
            symbol_id: SymbolId::new(child.parent_symbol.id),
            instance_id: SymbolInstanceId::new(child.from_instance.id),
        },
        to: SymbolNodeId {
            symbol_id: SymbolId::new(child.symbol_ref.to_symbol),
            instance_id: SymbolInstanceId::new(child.symbol_instance.id),
        },
        occurrence: Occurrence {
            file: FileId::new(child.from_object.id),
            offset_range: range_bounds_to_offsets(&child.symbol_ref.from_offset_range).unwrap(),
        },
        stated: Stated::of(child.symbol_ref.roles, child.symbol_ref.relation),
    }
}

/// The reference of an edge the index found between two of the answer's
/// instances (`nodes`), or `None` when an end is not one of them.
fn implicit_reference(
    edge: &ImplicitEdge,
    nodes: &HashMap<i64, (SymbolId, SymbolInstanceId)>,
) -> Option<DrawnReference> {
    let (from_symbol, from_instance) = nodes.get(&edge.from_instance_id)?;
    let (_, to_instance) = nodes.get(&edge.to_instance_id)?;
    Some(DrawnReference {
        from: SymbolNodeId {
            symbol_id: from_symbol.clone(),
            instance_id: *from_instance,
        },
        to: SymbolNodeId {
            symbol_id: SymbolId::new(edge.to_symbol),
            instance_id: *to_instance,
        },
        occurrence: Occurrence {
            file: FileId::new(edge.from_object),
            offset_range: range_bounds_to_offsets(&edge.from_offset_range).unwrap(),
        },
        stated: Stated::of(edge.roles, edge.relation),
    })
}

/// WHAT THE ENGINE DOES NOT RUN YET, the first in the order written, and
/// what it says of it, at the words it is about: a set step it cannot run
/// ([`set_value::not_run_yet`]), and a relationship expression decided on
/// the pair over two tables (`has and not refs`, `calls and has`, a bare
/// `not calls`: [`index::edge::EdgeClass::TwoTable`]), whose read is unit
/// TT1.  A group expression (`calls and writes`, `refs and not calls`) runs
/// (unit PA2, the grouped read).  Such a query passed every refusal of the
/// language; the reference evaluator answers it.
pub(crate) fn not_run_yet(statements: &[Rc<Statement>]) -> Option<(crate::span::Span, String)> {
    statements.iter().find_map(|s| {
        pair_not_run_yet(s).or_else(|| set_value::not_run_yet(std::slice::from_ref(s)))
    })
}

/// A statement reached from its parent by an expression decided on the
/// pair over two tables, refused at the words that wrote it (its own, or its block's
/// `context` line).
fn pair_not_run_yet(s: &Statement) -> Option<(crate::span::Span, String)> {
    s.edge_expr()
        .pair()
        .filter(|pair| pair.class() == index::edge::EdgeClass::TwoTable)?;
    let setting = s.context().relationship().setting()?;
    let written = setting.value().written().unwrap_or_default();
    Some((
        setting.place().clone(),
        format!("`{written}` is not supported yet: the engine cannot run it"),
    ))
}

/// What law 8 reads of each statement ([`core::CoreRecord`]), in the order
/// of `statements`: whether it starts something ([`Statement::starts`]),
/// its parent's position and the positions of the statements whose labels
/// it uses.  A parent or a provider outside `statements` has no position:
/// the query's own root wraps every top-level statement and must not join
/// them into one graph.
pub(super) fn core_records(statements: &[Rc<Statement>]) -> Vec<core::CoreRecord> {
    let index: HashMap<*const Statement, usize> = statements
        .iter()
        .enumerate()
        .map(|(i, s)| (Rc::as_ptr(s), i))
        .collect();
    statements
        .iter()
        .map(|s| core::CoreRecord {
            starts: s.starts(),
            // A `no` child is a component of its own: resolved by itself,
            // then tested from its parent (`role::starts`).
            parent: s
                .parent()
                .and_then(|p| p.upgrade())
                .filter(|_| !matches!(s.kind(), ChildKind::No))
                .and_then(|p| index.get(&Rc::as_ptr(&p)).copied()),
            uses: s
                .get_state()
                .dependencies
                .iter()
                .filter(|dep| dep.dependency_role == DependencyRole::User)
                .filter_map(|dep| index.get(&Rc::as_ptr(&dep.dependency)).copied())
                .collect(),
        })
        .collect()
}

/// Canonicalize resolved symbol ids for label resolution: sorted, deduped.
///
/// Selection nodes are per-INSTANCE and arrive in raw, unordered SQL result
/// order (the selection queries have no ORDER BY, so the order is
/// plan-dependent), and a symbol with N instances appears N times.  The
/// resolved ids feed ephemeral-op cache keys verbatim (`hash_params` folds
/// the sequence), so without canonicalization the same logical resolution
/// produces different layer hashes run-to-run — duplicate cache entries and
/// near-zero reuse.  Sorting + deduping also matches what the layer actually
/// stores: duplicate rows are collapsed by `ON CONFLICT DO NOTHING` on
/// insert anyway.
pub(crate) fn canonical_ids(ids: impl Iterator<Item = i64>) -> Vec<i64> {
    let mut ids: Vec<i64> = ids.collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// The parent-child relation of the engine: required and optional statements.
/// A drawn statement is in neither direction of it ([`drawn`]): it has no
/// parent here, and its parent does not count it among its children.
impl Hierarchy for Statement {
    fn parent(&self) -> Option<Weak<Statement>> {
        match self.kind {
            ChildKind::Plain | ChildKind::Some | ChildKind::No => self.parent.borrow().clone(),
            ChildKind::Drawn(_) => None,
        }
    }

    fn set_parent(&self, parent: Weak<Statement>) {
        *self.parent.borrow_mut() = Some(parent);
    }

    fn children(&self) -> StatementIter {
        Box::new(
            self.scope()
                .statements()
                .filter(|child| !matches!(child.kind, ChildKind::Drawn(_))),
        )
    }
}
