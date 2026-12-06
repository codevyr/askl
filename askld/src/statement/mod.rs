use crate::cfg::{ControlFlowGraph, EdgeList, HasEdge, HasEdgeList, NodeList, SymbolNodeId};
use crate::command::{Command, ComputeResult, LabeledStatements};
use crate::diagnostic::{Diagnostic, DiagnosticKind};
use crate::execution_context::{statement_key, ExecutionContext, TieBreak};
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
    name_filter, optional_notifier_blocks, typed_selector_text, typed_selectors_for,
    word_a_bare_name_cannot_replace, LabelResolutions, NotificationContext,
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
mod notices;
pub(crate) mod optional;
mod parse;
pub(crate) mod predicate;
pub(crate) mod probe;
pub(crate) mod role;
mod scope_helpers;
pub(crate) mod staged;

pub use self::context::BlockContext;
pub use self::core::Role;
pub use self::drawn::ChildKind;
pub use self::parse::{build_dependency_graph, build_empty_statement, build_statement};
pub(crate) use self::parse::{is_context_line, CONTEXT_BEGINS_ITS_LINE};
pub use self::predicate::StatementPredicate;

use self::scope_helpers::{
    build_children_scope, build_family_demands, build_parent_scope, either_side_scoped, is_echo,
};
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
}

impl ExecutionResult {
    pub fn new(
        nodes: NodeList,
        edges: EdgeList,
        has_edges: HasEdgeList,
        warnings: Vec<Diagnostic>,
        edges_truncated: Vec<SymbolId>,
    ) -> ExecutionResult {
        ExecutionResult {
            nodes,
            edges,
            has_edges,
            warnings,
            edges_truncated,
        }
    }
}

pub struct PropagationResult {
    pub changed: bool,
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
        let span = statement.command().query_statement_span();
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

/// Whether an edge to `neighbour` means someone will read this statement's
/// ROWS as if they were the whole answer.
///
/// One law decides it, and [`Statement::notify`] fences the same sentence:
/// **truncated rows may only travel where they cannot narrow an independent
/// selection.**  An [`is_echo`] neighbour has none — it derives from us
/// (`derive_from_parent`) or re-displays what we found, so a bound on our rows
/// simply bounds the echo too, and our own truncation warning already says so.
/// Any other neighbour computes a selection of its own, which `constrain_*`
/// then retains against our rows, silently pruning neighbours of the rows we
/// never fetched.
///
/// `PreSeedSibling` carries no data at all.  `PreSeedLabel` always counts,
/// echo or not: `run_trees` reads the selection for `@label` resolution,
/// and a truncated, order-arbitrary id set would both seed the layer wrongly
/// and destabilise its input hash.
fn edge_consumes_rows(role: &DependencyRole, neighbour: &Rc<Statement>) -> bool {
    match role {
        DependencyRole::PreSeedSibling => false,
        DependencyRole::PreSeedLabel(_) => true,
        DependencyRole::Parent | DependencyRole::Child | DependencyRole::User => {
            !is_echo(neighbour)
        }
    }
}

/// Budget gates + scope construction for a statement's READ phase (Phase R).
///
/// Budget-pushdown safety: only a BARE statement may bound its read by the
/// result budget, and two gates decide whether it is bare.  Both must hold;
/// neither subsumes the other.
///
///  1. No edge consumes its rows.  [`edge_consumes_rows`] answers that per
///     edge; if any edge says yes, the budget goes.
///  2. No `Scope` on either side ([`either_side_scoped`]).  It catches the
///     case where this statement's own neighbourhood rows feed a Rust-side
///     intersection, which gate 1 cannot see from the edges.
///
/// The [`ReadBound`] carries the decision to `find_symbol`, which only
/// applies it.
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
    let rows_consumed = {
        let st = statement.get_state();
        st.dependencies
            .iter()
            .any(|d| edge_consumes_rows(&d.dependency_role, &d.dependency))
            || st
                .dependents
                .iter()
                .any(|d| edge_consumes_rows(&d.dependency_role, &d.statement))
    };
    let parent_scope = build_parent_scope(statement, ctx);
    let children_scope = build_children_scope(statement, ctx);
    let demands = build_family_demands(statement);
    let bare = !rows_consumed && !either_side_scoped(&parent_scope, &children_scope);
    let bound = ReadBound::of(&eph, bare);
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
    /// A `context` line: no statement of its own, kept among the top-level
    /// statements in the order written (`crate::parser`).
    context_line: bool,
    /// The refusal of a statement that starts from nothing definite
    /// ([`anchor`]), made when it was parsed and given when the query runs,
    /// before anything is read.
    refused: RefCell<Option<pest::error::Error<Rule>>>,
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
        )
    }

    pub fn new_full(
        command: Command,
        context: BlockContext,
        scope: Rc<dyn Scope>,
        mode: TraversalMode,
        kind: ChildKind,
        quiet: bool,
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
            context_line,
            refused: RefCell::new(None),
        })
    }

    /// Refuse to run this statement, with `error`, when the query runs.
    pub(super) fn refuse_when_run(&self, error: pest::error::Error<Rule>) {
        *self.refused.borrow_mut() = Some(error);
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
            ChildKind::Plain | ChildKind::Some => None,
        }
    }

    /// The statement whose braces this one is written in, whatever its
    /// kind: for showing the query as it was written.
    pub fn written_parent(&self) -> Option<Rc<Statement>> {
        self.parent.borrow().as_ref().and_then(|p| p.upgrade())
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

    /// Count total selected nodes across all selectors, without cloning.
    /// Returns None if no selector has a selection.
    fn selection_node_count(&self, ctx: &ExecutionContext) -> Option<usize> {
        let mut total: Option<usize> = None;
        ctx.registry
            .for_each_selector(self.command().selectors(), |selector, state| {
                if let Some(sel) = selector.get_selection(state) {
                    *total.get_or_insert(0) += sel.nodes.len();
                } else {
                    total = None;
                }
            });
        total
    }

    pub fn has_selection(&self, ctx: &ExecutionContext) -> bool {
        self.selection_node_count(ctx).is_some()
    }

    /// Whether any selector's selection stopped at the result budget's LIMIT,
    /// without cloning (`get_selection` builds a merged copy).  `Selection::
    /// extend` ORs the flag, so asking per selector matches what the merged
    /// selection would say.  Read by the budget fence in [`Statement::notify`].
    fn selection_is_budget_bounded(&self, ctx: &ExecutionContext) -> bool {
        let mut bounded = false;
        ctx.registry
            .for_each_selector(self.command().selectors(), |selector, state| {
                if let Some(sel) = selector.get_selection(state) {
                    bounded |= sel.budget_bounded;
                }
            });
        bounded
    }

    pub fn propagation_priority(&self, ctx: &ExecutionContext) -> usize {
        self.selection_node_count(ctx).unwrap_or(usize::MAX)
    }

    /// Check if this statement's selectors have been computed (added to registry).
    pub(crate) fn is_computed(&self, ctx: &ExecutionContext) -> bool {
        self.command()
            .selectors()
            .all(|s| ctx.registry.contains(&s.id()))
    }

    /// EACH TOP-LEVEL STATEMENT IS ANSWERED WHOLE BEFORE THE NEXT STARTS
    /// (unit C5), trees in source order: phases M, P and R, then its core
    /// and its optional statements (the compiled core, then
    /// [`Self::run_tree_worklist`], then, with the switch of A4 on, the
    /// optional statements from their neighbours' final rows, [`optional`]),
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
    /// - **Phase P (probe, concurrent):** cardinality probes + refinement
    ///   rounds under the tree-complete visibility — see [`probe`] for the
    ///   full contract.
    /// - **Phase R (read, concurrent):** every statement's selection +
    ///   neighbourhood queries run via [`Command::compute_selection`] under
    ///   the tree-complete visibility, overlapped with `join_all` and applied
    ///   in pre-order.  A nested layer creator's rows are therefore visible
    ///   to its ancestors' neighbourhood queries and vice versa — the
    ///   symmetry the composition model assumes (`search("a"){search("b")}`
    ///   composes because each side's Phase R sees the other's layer).
    ///
    /// Trees run sequentially, so cross-tree `@label` deps and layer chaining
    /// always see prior trees answered whole — this subsumes the old
    /// PreSeedSibling pre-drains (the edges still exist for the notification
    /// pass and the budget gate).  A `@label` always references a statement
    /// from an EARLIER tree (enforced at parse time by
    /// `build_dependency_graph`'s ordering rule), which has been answered by
    /// the time the referencing tree starts — so a layer's `@label` and a
    /// use `#label` both read the dependency's final selection, never a
    /// mid-phase one.  Nothing of a later tree is visible to an earlier
    /// one: its layers are not yet made when the earlier tree is answered.
    ///
    /// With the switch of unit A4 on, the compiler decides right after wave
    /// 0 of each tree which of its cores it takes ([`compiled::TreePlan`]);
    /// their statements are not refined and their own reads are not made,
    /// since the compiled read replaces both (unit A4c, [`compiled`]).  Off,
    /// nothing of it runs and the worklist answers every core.
    async fn run_trees(
        &self,
        ctx: &mut ExecutionContext,
        cfg: &ControlFlowGraph,
        all_statements: &Vec<Rc<Statement>>,
    ) -> Result<(), pest::error::Error<Rule>> {
        let _span = tracing::info_span!("run_trees").entered();

        let top_level: Vec<Rc<Statement>> = self.scope().statements().collect();
        for (position, top) in top_level.into_iter().enumerate() {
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
            // statement's layers' rows by them under either executor (unit
            // L1).
            for m in staged
                .iter()
                .filter(|m| m.statement.command().has_layer_spec())
            {
                ctx.compiled
                    .layers_made
                    .insert(statement_key(&m.statement), m.layer_ids.clone());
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

            // ---- Phase P: cardinality probes, concurrent, under
            // tree-complete visibility (see `probe`). ----
            let statements: Vec<Rc<Statement>> =
                staged.iter().map(|s| s.statement.clone()).collect();
            probe::wave_zero(ctx, cfg, &statements).await?;
            // The switch of unit A4: which cores of this tree the compiler
            // takes, decided from wave 0, which is all the plan reads.
            // Its root chosen with the count reads where the direction of a
            // core is in doubt (unit A4d, [`compiled::count_walks`]).
            // A label use in a core the compiler takes is given its labels'
            // rows first, the operand read placed `stage=before` (unit C1,
            // [`given`]): the plan counts them and the core binds them.  A
            // materialised source has its layers' rows read there too (unit
            // C3): given the same way when few, read by the core's read by
            // its layers when many.
            let tree_plan = if ctx.compile_core {
                given::give_before_placement(ctx, cfg, all_statements, self, position).await?;
                compiled::count_walks(ctx, cfg, all_statements, self, position).await?;
                let plan = compiled::Plan::of(all_statements, self, ctx);
                // Kept for `askl explain`, which prints the placement made.
                ctx.compiled
                    .placements
                    .push((position, plan.placed.clone()));
                Some(compiled::TreePlan::decide(
                    plan,
                    all_statements,
                    position,
                    &ctx.compiled.given,
                    &ctx.compiled.layered,
                ))
            } else {
                None
            };
            let compiled_here: HashSet<usize> = tree_plan
                .as_ref()
                .map_or_else(HashSet::new, |t| t.compiled(all_statements));
            let not_refined: HashSet<usize> = tree_plan
                .as_ref()
                .map_or_else(HashSet::new, |t| t.not_refined(all_statements));
            probe::refine(ctx, cfg, &statements, &not_refined).await?;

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
                let (eph, parent_scope, children_scope, demands, bound) =
                    stage_read(ctx, &m.statement);
                let probe_ids = ctx.probes.resolved(statement_key(&m.statement)).cloned();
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
            // rows.  With the switch of unit A4 on, the cores the compiler
            // takes are read first ([`compiled::compile_tree`]); the worklist
            // then sends their statements nothing. ----
            // A lone label use is then given its rows (unit C1), where a
            // notification from its label used to give them.
            if let Some(tree_plan) = &tree_plan {
                compiled::compile_tree(ctx, cfg, all_statements, self, tree_plan).await?;
                given::give_lone(ctx, cfg, &tree).await?;
            }
            // Keep the order of `all_statements`, which seeds the worklist.
            let members: HashSet<*const Statement> = tree.iter().map(Rc::as_ptr).collect();
            let tree: Vec<Rc<Statement>> = all_statements
                .iter()
                .filter(|s| members.contains(&Rc::as_ptr(s)))
                .cloned()
                .collect();
            self.run_tree_worklist(ctx, cfg, &tree, &members).await?;
            // AN OPTIONAL STATEMENT IS READ FROM ITS NEIGHBOUR'S FINAL ROWS
            // (unit O1b): last, once every core of the tree is final (the
            // compiled ones, and those the worklist answered), outward, as
            // placed; the worklist notified none of them.
            if let Some(tree_plan) = &tree_plan {
                optional::read_optional_statements(
                    ctx,
                    cfg,
                    all_statements,
                    &tree_plan.plan.ir,
                    &tree_plan.plan.placed,
                    position,
                )
                .await?;
            }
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
        // ordering is structural.  The edges survive for their two
        // remaining readers — the notification pass (`notify`
        // short-circuits every `PreSeed*` edge explicitly) and the
        // budget gate in `stage_read` (`PreSeedSibling` is the one
        // dependent role with no data flow, so it does NOT clear the
        // budget).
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

    /// One tree's worklist, run as the last step of its tree
    /// ([`Self::run_trees`]).  `members` are the tree's statements: a
    /// dependent outside it is a label use of a later tree, which takes the
    /// label's rows when its own tree starts.
    ///
    /// A label is used only by later top-level statements (the label order,
    /// `parse::refuse_out_of_order`), and nothing else crosses a `;`: a
    /// tree's statements notify only each other and the label uses of later
    /// trees.  So each tree reaches its fixpoint before the next starts, and
    /// a label use is given its label's final rows FIRST, before its parent
    /// or its children notify it.  With one worklist over every tree, that
    /// was a matter of which equally ready statement was taken first: taken
    /// the other way round, a parent reached the use before its label had
    /// spoken and the query was refused as a "circular dependency" (N4, A4;
    /// `quiet @x "a"; "main" { #x }`).
    async fn run_tree_worklist(
        &self,
        ctx: &mut ExecutionContext,
        cfg: &ControlFlowGraph,
        statements: &[Rc<Statement>],
        members: &HashSet<*const Statement>,
    ) -> Result<(), pest::error::Error<Rule>> {
        let mut worklist = Worklist::new();

        // Every label use of this tree takes its label's rows first: each
        // label's statement is in an earlier tree, at its fixpoint.  One
        // given its rows already (the switch of A4 on, unit C1) is not
        // notified: a compiled core's statement is final, and a lone use has
        // its rows.
        for stmt in statements {
            let key = statement_key(stmt);
            if ctx.compiled.is_final(key) || ctx.compiled.is_lone(key) {
                continue;
            }
            let providers: Vec<Rc<Statement>> = stmt
                .get_state()
                .dependencies
                .iter()
                .filter(|d| d.dependency_role == DependencyRole::User)
                .map(|d| d.dependency.clone())
                .collect();
            for provider in providers {
                let entries: Vec<StatementDependent> = provider
                    .get_state()
                    .dependents
                    .iter()
                    .filter(|d| {
                        d.dependency_role == DependencyRole::User && Rc::ptr_eq(&d.statement, stmt)
                    })
                    .cloned()
                    .collect();
                for entry in entries {
                    let issuer = Issuer {
                        statement: Some(statement_key(stmt)),
                        step: Step::Notify(statement_key(&provider)),
                    };
                    issued_for(issuer, provider.notify(ctx, cfg, &entry)).await?;
                }
            }
        }

        // Seed: every statement that already has a selection after root initialization.
        for stmt in statements {
            if stmt.has_selection(ctx) {
                worklist.schedule(stmt.clone());
            }
        }

        while let Some(current_statement) = worklist.pop_next(ctx) {
            ctx.worklist_taken
                .push(current_statement.command().span().start());
            // Filtering is NOT re-applied: a command's filters are part of
            // the predicate its rows were selected with, so re-running them
            // Rust-side would be a no-op over rows that already satisfy them.

            // No selection → nothing to propagate.
            if !current_statement.has_selection(ctx) {
                continue;
            }

            let stmt_label: String = current_statement
                .command()
                .selectors()
                .map(|s| s.name().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            let _statement_iteration: tracing::span::EnteredSpan =
                tracing::info_span!("statement_iteration", stmt = %stmt_label).entered();

            // Yield to the runtime so tokio::time::timeout can fire if the
            // query has exceeded its deadline.
            tokio::task::yield_now().await;

            // Notify dependents; reschedule those whose selection changed.
            // They are all ready at once; the tie order says in which order.
            let mut dependents = current_statement.get_state().dependents.clone();
            ctx.tie_break.arrange(&mut dependents);
            for dependent in dependents {
                // A label use of a later tree: it takes the label's rows when
                // its tree starts, once these are final.
                if !members.contains(&Rc::as_ptr(&dependent.statement)) {
                    continue;
                }
                // A statement of a compiled core is final (unit A4's switch;
                // never with it off): nothing narrows or derives it.
                if ctx.compiled.is_final(statement_key(&dependent.statement)) {
                    continue;
                }
                // An optional statement is read once its tree's cores are
                // final, from its neighbour's final rows (unit O1b, with the
                // switch on): the worklist notifies it of nothing.
                if ctx.compile_core && dependent.statement.get_state().role == Role::Optional {
                    continue;
                }
                let issuer = Issuer {
                    statement: Some(statement_key(&dependent.statement)),
                    step: Step::Notify(statement_key(&current_statement)),
                };
                let result =
                    issued_for(issuer, current_statement.notify(ctx, cfg, &dependent)).await?;
                if result.changed {
                    worklist.schedule(dependent.statement.clone());
                }
            }
        }

        Ok(())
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

        // Each top-level statement answered whole, in the order written.
        // `run_trees` resolves `@label` references via the `PreSeedLabel`
        // edges installed above — each dependency lives in an earlier tree,
        // answered whole, so its final selection is simply read.
        self.run_trees(ctx, cfg, &statements).await?;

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
        for statement in statements.iter() {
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
    /// 4. **Implicit edges**: discovered via DB query between all selected instances.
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
        all_nodes: &HashSet<SymbolInstanceId>,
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
            all_nodes.contains(&SymbolInstanceId::new(from))
                && all_nodes.contains(&SymbolInstanceId::new(to))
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
                if all_nodes.contains(&inst_id) {
                    instance_to_node.insert(
                        node.symbol_instance.id,
                        (SymbolId::new(node.symbol.id), inst_id),
                    );
                }
            }
        }

        // Canonical order: all_nodes is a HashSet with random iteration
        // order, and these ids become rendered binds in the SQL-cache key
        // for find_edges_between.
        let all_ids = index::db_diesel::canonical_ids(all_nodes.iter().copied());
        // E1/F2: `truncated_instances` names the source instances whose
        // out-edge list hit the per-node cap.  Mapped to SYMBOLS below (the
        // client's fetch-more request is symbol-keyed) and surfaced on the
        // response as `edges_truncated`.
        let mut edges_truncated: Vec<SymbolId> = Vec::new();
        let mut edge_warnings: Vec<Diagnostic> = Vec::new();
        match index.find_edges_between(&all_ids, &ctx.eph).await {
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

    /// Containment edges among the answer's nodes.
    ///
    /// Asks the index for the containments BETWEEN result nodes rather than
    /// reading each statement's `has_parents`/`has_children` families and
    /// discarding every pair with an endpoint outside the answer. Those
    /// families are sized by the neighbourhood, not the answer: bare
    /// `mod("amdgpu")` walked 178,807 of them to emit **zero** has-edges.
    /// This mirrors what `collect_ref_edges` already does for reference edges
    /// via `find_edges_between`.
    ///
    /// Keeps the TIGHTEST container per child. Ties are real — a module
    /// instance and a file instance both span `[0, EOF)` of the same object —
    /// and the old traversal broke them by statement iteration order, which
    /// was arbitrary but not meaningfully stable. The tie-break is now an
    /// explicit total order (span, then parent instance id) so the same query
    /// gives the same graph.
    async fn collect_has_edges(
        ctx: &ExecutionContext,
        all_nodes: &HashSet<SymbolInstanceId>,
        index: &index::db_diesel::Index,
    ) -> anyhow::Result<HasEdgeList> {
        let _span = tracing::debug_span!("collect_has_edges").entered();

        // Canonical order: `all_nodes` is a HashSet with random iteration
        // order, and these ids become rendered binds in the SQL-cache key.
        let all_ids = index::db_diesel::canonical_ids(all_nodes.iter().copied());
        // Propagated, not swallowed: this call is where a layer-isolation
        // breach bails, and returning an empty list there would hand back a
        // plausible answer that merely has no containment in it.
        let pairs = index.find_has_edges_between(&all_ids, &ctx.eph).await?;

        // How many of the answer's nodes each candidate container holds.
        // This is the tie-break: see the fold below.
        let mut children_of: HashMap<i64, usize> = HashMap::new();
        for pair in &pairs {
            let parent_id = SymbolInstanceId::new(pair.parent_instance);
            let child_id = SymbolInstanceId::new(pair.child_instance);
            if all_nodes.contains(&parent_id) && all_nodes.contains(&child_id) {
                *children_of.entry(pair.parent_instance).or_insert(0) += 1;
            }
        }

        // child instance -> (edge, rank) where rank orders containers by how
        // tightly they constrain the child.
        let mut best_per_child: HashMap<SymbolInstanceId, (HasEdge, (i64, usize, i64))> =
            HashMap::new();
        for pair in pairs {
            let parent_id = SymbolInstanceId::new(pair.parent_instance);
            let child_id = SymbolInstanceId::new(pair.child_instance);
            // Binding both ends in SQL is what makes this cheap; this check is
            // what makes it CORRECT. They are deliberately not the same
            // mechanism — a graph must never name a node the answer does not
            // contain, and that must not depend on a query staying right.
            if !all_nodes.contains(&parent_id) || !all_nodes.contains(&child_id) {
                continue;
            }
            let parent_span = range_bounds_to_offsets(&pair.parent_offset_range)
                .map(|(start, end)| (end - start) as i64)
                .unwrap_or(i64::MAX);
            let edge = HasEdge {
                parent: SymbolId::new(pair.parent_symbol),
                child: SymbolId::new(pair.child_symbol),
                parent_instance: parent_id,
                child_instance: child_id,
            };
            // Rank a container by how much it constrains this child:
            //   1. byte extent — a tighter range admits less;
            //   2. how many of the answer's nodes it holds — with equal
            //      extent, the container holding fewer of them pins the child
            //      down more (and is itself held by the roomier ones);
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
    pub fn execute<'a>(
        &'a self,
        ctx: &'a mut ExecutionContext,
        cfg: &'a ControlFlowGraph,
    ) -> Pin<Box<dyn Future<Output = Result<ExecutionResult, pest::error::Error<Rule>>> + 'a>> {
        Box::pin(self.execute_here(ctx, cfg))
    }

    async fn execute_here(
        &self,
        ctx: &mut ExecutionContext,
        cfg: &ControlFlowGraph,
    ) -> Result<ExecutionResult, pest::error::Error<Rule>> {
        let statements = self.compute_nodes(ctx, cfg).await?;

        let mut warnings = self.gather_warnings(&statements);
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
        warnings.extend(issued_for(for_notices, notices::notices(&statements, ctx, cfg)).await);
        warnings.extend(hiding.said);

        let _collect_results = tracing::debug_span!("collect_results").entered();
        let mut node_map: HashMap<i64, index::db_diesel::SelectionNode> = HashMap::new();
        // A quiet statement's tree is computed and not drawn: what it
        // selects is in the answer only where a drawn statement selects it
        // too.  Its warnings stand (above): they are about what it computed.
        for statement in statements.iter().filter(|s| s.is_drawn()) {
            if let Some(selection) = statement.get_selection(ctx) {
                let span = statement.command.query_statement_span();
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

        let all_nodes = HashSet::<SymbolInstanceId>::from_iter(
            node_map.keys().map(|id| SymbolInstanceId::new(*id)),
        );

        let for_answer = Issuer {
            statement: None,
            step: Step::Answer,
        };
        let (ref_edges, edges_truncated, edge_warnings) = issued_for(
            for_answer,
            Self::collect_ref_edges(&statements, ctx, &all_nodes, &cfg.index),
        )
        .await;
        warnings.extend(edge_warnings);
        let has_edges = issued_for(
            for_answer,
            Self::collect_has_edges(ctx, &all_nodes, &cfg.index),
        )
        .await
        .map_err(|e| {
            pest::error::Error::new_from_span(
                pest::error::ErrorVariant::CustomError {
                    message: e.to_string(),
                },
                self.command.query_statement_span().as_pest_span(),
            )
        })?;

        Ok(ExecutionResult::new(
            NodeList(node_map.into_values().collect()),
            ref_edges,
            has_edges,
            warnings,
            edges_truncated,
        ))
    }

    /// Notify the dependent statement's execution state about change in the
    /// state of a dependency.
    ///
    /// When children notify their parent (role=Parent) they **conjoin**: the
    /// parent is constrained once per participating child, against that
    /// child's own selection, so it retains only nodes that have evidence
    /// with EVERY one of them.  `X { A ; B }` means *has evidence with A and
    /// with B*; the disjunction is spelled `X { A B }`, several selectors in
    /// one command.  An empty participant therefore empties the parent, just
    /// as a lone empty child does today.
    ///
    /// No deferral: each conjunct is an independently sound upper bound and
    /// `retain` is monotone and idempotent, so children may constrain in any
    /// order, as they resolve, and re-constraining by an already-applied
    /// sibling is a no-op.  The worklist reschedules the parent on every
    /// child's change, which is what makes the fixpoint the full conjunction.
    pub async fn notify(
        &self,
        ctx: &mut ExecutionContext,
        cfg: &ControlFlowGraph,
        dependent: &StatementDependent,
    ) -> Result<PropagationResult, pest::error::Error<Rule>> {
        let _update_dependency: tracing::span::EnteredSpan =
            tracing::debug_span!("notify").entered();

        // PreSeed edges carry no selection data — they exist only to
        // express "compute me after this dep's selection has applied."
        // Ordering is guaranteed by sequential tree execution (labels
        // reference earlier trees only); by the time `run_tree_worklist` is
        // calling `notify`, the receiver's `compute_selected` has
        // already run with the right `eph` and resolved labels.
        // Nothing to propagate.
        if dependent.dependency_role.is_pre_seed() {
            return Ok(PropagationResult { changed: false });
        }

        // The budget law, fenced where both ends of the edge are visible:
        // **truncated rows may only travel where they cannot narrow an
        // independent selection.**  [`edge_consumes_rows`] establishes it by
        // clearing the result budget for every edge that carries rows; this
        // assert catches a change that lets one slip through.
        //
        // Two ways an edge is safe.  The receiver is an echo — it has no
        // selection of its own to lose, it derives from us.  Or the rule for
        // optional statements already blocks this notification, which is how a
        // truncated flag travels BACK from an echo we just fed: the echo is an
        // optional statement by construction, so it may seed a receiver that
        // has nothing but may never narrow one that has resolved.  That second
        // arm asks [`optional_notifier_blocks`] rather than restating it — a
        // fence that disagreed with the rule it guards would be worse than
        // none.
        //
        // It cannot live in `constrain_selection`, where the rows are actually
        // retained against: that sees a bare `Selection` and has no way to
        // tell an echo from a statement with an independent selection to lose.
        debug_assert!(
            !self.selection_is_budget_bounded(ctx)
                || is_echo(&dependent.statement)
                || optional_notifier_blocks(
                    self.get_state().role,
                    dependent.statement.has_selection(ctx)
                ),
            "a budget_bounded (truncated) selection reached a data-originating \
             dependent: composition would treat the rows that fit the LIMIT as \
             the whole answer"
        );

        if dependent.dependency_role == DependencyRole::Parent {
            // A child takes part iff it has selectors and is not a display-only
            // optional unit — the membership test is unchanged; only what we do
            // with the members is.  Collect the participants' selections up
            // front so the immutable `ctx` read is over before the mutable
            // `notify_from_selection` calls begin.  These are `Rc` HANDLES, not
            // owned copies -- they alias the children's live registry entries.
            // What keeps the snapshot honest is `Rc::make_mut` in
            // `constrain_by_*`: a constrain that fires while these are held
            // copies first, so no participant observes a mid-loop narrowing.
            // Mutating a selection through any path that is not copy-on-write
            // would break the conjunction fixpoint here.  Each carries its own
            // role, because an optional participant may seed the
            // parent but may not narrow it (`optional_notifier_blocks`).  And
            // each its own relationship: a child's word says how THAT child is
            // reached, so siblings with different words are each tested on
            // their own line (`"a" { calls "b"; has "c" }`).
            let selections: Vec<(crate::span::Span, Role, Edge, Rc<Selection>)> = dependent
                .statement
                .children()
                .filter(|child| child.command().has_selectors() && !is_echo(child))
                .filter_map(|child| {
                    let text = child.command().query_statement_span().clone();
                    let role = child.get_state().role;
                    let edge = child.edge_expr().row_test();
                    child.get_selection(ctx).map(|sel| (text, role, edge, sel))
                })
                .collect();

            // Nothing to conjoin yet — an unresolved participant simply has
            // not spoken.  It will notify when it resolves, and its conjunct
            // will narrow the parent then.
            if selections.is_empty() {
                return Ok(PropagationResult { changed: false });
            }

            let mode = dependent.statement.listing_mode();
            let parent_scope = build_parent_scope(&dependent.statement, ctx);
            let demands = build_family_demands(&dependent.statement);
            // The children scope stays the UNION of the participants' ids.
            // It bounds the neighbourhood PREFETCH, not the semantics: the
            // gate is the per-child constrain below.  Intersecting it would
            // drop the edges to the siblings the parent is displayed with.
            //
            // A participant that is cut is bound by the rows it has: the
            // scope says it holds only part of its side either way.
            let scope_ids =
                index::db_diesel::canonical_ids(selections.iter().flat_map(|(_, _, _, sel)| {
                    match sel.instance_ids() {
                        Operand::Whole(rows) => rows.into_ids(),
                        Operand::Cut(rows) => rows.legacy_cut_ids().to_vec(),
                    }
                }));
            // Only the participants are in it; a sibling that has not
            // spoken yet is not, so the families read here speak for these
            // ids and no further.
            let children_scope = ScopeContext::Scope {
                ids: scope_ids,
                filter: None,
                whole_side: false,
            };
            // Only the second budget gate applies here; the children scope
            // above is a `Scope`, so the budget goes.
            let bound = ReadBound::of(
                &ctx.eph,
                !either_side_scoped(&parent_scope, &children_scope),
            );

            // What a probe found for the parent, if one resolved it: a
            // derive stays within it (see `NotificationContext::within`).
            let within: Option<Set<SymbolInstanceId, Whole>> = ctx
                .probes
                .resolved(statement_key(&dependent.statement))
                .cloned();

            // One constrain per participant.  The FIRST call may find the
            // parent without a selection and derive it from that child
            // alone; every later call sees a selection and constrains it, so
            // the fixpoint is the intersection — and derivation runs at most
            // once, with no extra SQL for the conjunction.
            let mut changed = false;
            for (child_text, child_role, rel_type, selection) in &selections {
                let res = dependent
                    .statement
                    .command()
                    .notify_from_selection(
                        dependent.statement.predicate(),
                        ctx,
                        &cfg.index,
                        selection,
                        child_text,
                        *child_role,
                        DependencyRole::Parent,
                        *rel_type,
                        mode,
                        dependent.statement.get_state().role == Role::Optional,
                        parent_scope.clone(),
                        children_scope.clone(),
                        demands,
                        bound,
                        within.as_ref(),
                    )
                    .await?;

                changed |= res.changed;
                dependent
                    .statement
                    .get_state_mut()
                    .warnings
                    .extend(res.warnings);
            }
            return Ok(PropagationResult { changed });
        }

        // Original flow for Child and User roles.
        // Resolve rel_type at the single call site instead of duplicating
        // the role-based match in each accept_notification implementation.
        let rel_type = match &dependent.dependency_role {
            DependencyRole::Child => dependent.statement.edge_expr().row_test(),
            DependencyRole::Parent | DependencyRole::User => self.edge_expr().row_test(),
            // Unreachable: PreSeed* notifications are short-circuited at
            // the top of `notify`.  Use the notifier's rel_type as a
            // defensive default rather than panic.
            DependencyRole::PreSeedSibling | DependencyRole::PreSeedLabel(_) => {
                self.edge_expr().row_test()
            }
        };
        let notif_ctx = NotificationContext {
            role: dependent.dependency_role.clone(),
            rel_type,
            mode: dependent.statement.listing_mode(),
            receiver_is_echo: is_echo(&dependent.statement),
            receiver_is_some: matches!(dependent.statement.kind(), ChildKind::Some),
            receiver_lists: dependent.statement.get_state().role == Role::Optional,
            within: ctx
                .probes
                .resolved(statement_key(&dependent.statement))
                .cloned(),
        };
        let parent_scope = build_parent_scope(&dependent.statement, ctx);
        let children_scope = build_children_scope(&dependent.statement, ctx);
        let demands = build_family_demands(&dependent.statement);
        // Only the second budget gate applies to a notification's read.
        let bound = ReadBound::of(
            &ctx.eph,
            !either_side_scoped(&parent_scope, &children_scope),
        );
        let res = dependent
            .statement
            .command()
            .accept_notification(
                dependent.statement.predicate(),
                ctx,
                &cfg.index,
                self,
                notif_ctx,
                parent_scope,
                children_scope,
                demands,
                bound,
            )
            .await?;

        let changed = res.changed;
        dependent
            .statement
            .get_state_mut()
            .warnings
            .extend(res.warnings);
        Ok(PropagationResult { changed })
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

/// What law 8 reads of each statement ([`core::CoreRecord`]), in the order
/// of `statements`: whether it starts something ([`Statement::starts`]),
/// its parent's position and the positions of the statements whose labels
/// it uses.  A parent or a provider outside `statements` has no position:
/// the query's own root wraps every top-level statement and must not join
/// them into one graph.
fn core_records(statements: &[Rc<Statement>]) -> Vec<core::CoreRecord> {
    let index: HashMap<*const Statement, usize> = statements
        .iter()
        .enumerate()
        .map(|(i, s)| (Rc::as_ptr(s), i))
        .collect();
    statements
        .iter()
        .map(|s| core::CoreRecord {
            starts: s.starts(),
            parent: s
                .parent()
                .and_then(|p| p.upgrade())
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

struct Worklist(Vec<Rc<Statement>>);

impl Worklist {
    fn new() -> Self {
        Worklist(Vec::new())
    }

    /// Add a statement to the worklist if not already present.
    fn schedule(&mut self, stmt: Rc<Statement>) {
        if !self.0.iter().any(|s| Rc::ptr_eq(s, &stmt)) {
            self.0.push(stmt);
        }
    }

    /// Remove and return the statement with the lowest propagation_priority;
    /// among equals, the one the execution's tie order picks.
    fn pop_next(&mut self, ctx: &mut ExecutionContext) -> Option<Rc<Statement>> {
        let priorities: Vec<usize> = self.0.iter().map(|s| s.propagation_priority(ctx)).collect();
        let idx = choose_ready(&priorities, &mut ctx.tie_break)?;
        Some(self.0.swap_remove(idx))
    }
}

/// The position of the item to take next: one of the lowest `priorities`,
/// chosen among equals by `tie`, in the order they are held.  Under the
/// default tie order this is the first of them, as `min_by_key` takes.
fn choose_ready(priorities: &[usize], tie: &mut TieBreak) -> Option<usize> {
    let least = *priorities.iter().min()?;
    let tied: Vec<usize> = (0..priorities.len())
        .filter(|&i| priorities[i] == least)
        .collect();
    Some(tied[tie.pick(tied.len())])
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
            ChildKind::Plain | ChildKind::Some => self.parent.borrow().clone(),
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

#[cfg(test)]
mod worklist_tests {
    use super::choose_ready;
    use crate::execution_context::{TieBreak, TieOrder};

    #[test]
    fn the_worklist_takes_the_least_selected_and_the_seed_breaks_ties() {
        // Positions 1, 3 and 4 are equally ready.
        let priorities = [3, 1, 2, 1, 1];
        let take = |order: TieOrder| choose_ready(&priorities, &mut TieBreak::new(order));
        assert_eq!(
            take(TieOrder::AsWritten),
            Some(1),
            "today's order: the first"
        );
        assert_eq!(take(TieOrder::Reversed), Some(4), "the last");
        let shuffled: std::collections::BTreeSet<_> = (0..32)
            .map(|seed| take(TieOrder::Shuffled(seed)).unwrap())
            .collect();
        assert_eq!(
            shuffled,
            [1, 3, 4].into(),
            "only tied items, each for some seed"
        );
        assert_eq!(
            choose_ready(&[], &mut TieBreak::new(TieOrder::Reversed)),
            None
        );
        assert_eq!(
            choose_ready(&[5], &mut TieBreak::new(TieOrder::Reversed)),
            Some(0)
        );
    }
}
