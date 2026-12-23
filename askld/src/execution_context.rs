use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use index::db_diesel::{EphContext, Selection};

use crate::span::Span;
use crate::statement::probe::ProbeFacts;
use crate::verb::{Selector, SelectorId, SelectorState};

pub struct SelectorRegistry(HashMap<SelectorId, SelectorState>);

impl SelectorRegistry {
    fn new() -> Self {
        Self(HashMap::new())
    }

    pub fn add(&mut self, selector: &dyn Selector, selection: Option<Selection>) {
        self.add_by_id(selector.id(), selection);
    }

    pub fn add_by_id(&mut self, id: SelectorId, selection: Option<Selection>) {
        self.0.insert(
            id,
            SelectorState {
                selection: selection.map(Rc::new),
            },
        );
    }

    pub fn contains(&self, id: &SelectorId) -> bool {
        self.0.contains_key(id)
    }

    /// The selections contributing to one statement, in selector order,
    /// borrowed rather than cloned.
    ///
    /// The accumulation rule [`crate::statement::Statement::get_selection`]
    /// merges by: a selector that has no selection RESETS the accumulation
    /// (the statement is not ready), and a later selector with one starts it
    /// again.  `None` means the statement has no selection;
    /// a returned vector is never empty.
    pub fn contributing_selections<'a, S>(&'a self, selectors: S) -> Option<Vec<&'a Rc<Selection>>>
    where
        S: Iterator<Item = &'a dyn Selector>,
    {
        let mut acc: Option<Vec<&'a Rc<Selection>>> = None;
        for selector in selectors {
            let entry = self
                .0
                .get(&selector.id())
                .expect("Selector should have been added");
            // Reads the state directly rather than through
            // `Selector::get_selection`, which is that field behind a deref
            // and has no overrides; going direct keeps the `Rc` so a
            // single-selector statement hands out a refcount bump.
            match entry.selection.as_ref() {
                Some(sel) => acc.get_or_insert_with(Vec::new).push(sel),
                None => acc = None,
            }
        }
        acc
    }
}

pub fn selector_state_with<R, S>(
    registry: &mut SelectorRegistry,
    selector: &S,
    f: impl FnOnce(&mut SelectorState) -> R,
) -> R
where
    S: Selector + ?Sized,
{
    let entry = registry
        .0
        .entry(selector.id())
        .or_insert_with(SelectorState::new);
    f(entry)
}

/// Default cardinality-probe cap: a probe fetching at most this many
/// instance ids resolves the statement exactly; more means "capped" and
/// the statement keeps its predicate-driven read.  Overridden per server
/// via `--probe-cap`.
pub const DEFAULT_PROBE_CAP: usize = 1000;

/// One cardinality probe made while executing a request — the probe-phase
/// counterpart of [`crate::command::LayerActivation`], recorded so tests
/// and diagnostics can observe which statements probed and how they
/// classified.
#[derive(Debug, Clone)]
pub struct ProbeActivation {
    /// The probed statement's source text.
    pub query_statement: String,
    /// `Some(n)` — resolved with exactly `n` instance ids (the emission
    /// switched to a by-id fetch); `None` — capped, predicate path kept.
    pub resolved: Option<usize>,
    /// The probed statement, by identity ([`statement_key`]).
    pub statement: usize,
}

pub struct ExecutionContext {
    pub registry: SelectorRegistry,
    /// Where the execution stands: the statement whose read is in flight,
    /// else the statement whose tree it answers ([`Progress`]).  A clone is
    /// the same record, read by whoever stops the execution.
    progress: Progress,
    /// Ephemeral visibility chain for the current request.
    pub eph: EphContext,
    /// Every eph-layer touch made while executing this request, in statement
    /// order.  Lets callers (tests, diagnostics) observe whether each layer
    /// was freshly populated or served from cache.
    pub layer_activations: Vec<crate::command::LayerActivation>,
    /// Cardinality-probe cap for this request (see [`DEFAULT_PROBE_CAP`]).
    pub probe_cap: usize,
    /// What the cardinality probes of this request found, what they tried,
    /// and every probe made, in statement order.  Written by the probe phase
    /// only ([`crate::statement::probe`]).
    pub probes: ProbeFacts,
    /// The budgets the plan is placed under ([`crate::plan::Budgets`]): the
    /// defaults unless a caller sets them.  Read where the execution places
    /// a tree's reads (`crate::statement::compiled`, `plan::place_reads`)
    /// and by `askl explain`.
    pub budgets: crate::plan::Budgets,
    /// What the compiled cores read and kept, and what the stages of a core
    /// too big for one read found: read again by the execution itself
    /// (`crate::statement::compiled`, `crate::plan::build`), and by `askl
    /// explain` and the tests.
    pub compiled: crate::statement::compiled::CompiledFacts,
    /// The IR the execution started from, as [`crate::plan::build::of_query`]
    /// built it from the parse: for `askl explain`, which prints it as the
    /// IR part.  `None` until the execution starts, and for a query refused
    /// before its IR.
    pub ir: Option<crate::plan::Ir>,
    /// The per-statement symbol cap: the answer shows at most this many
    /// symbols of each statement, unless the statement's `limits(symbols=…)`
    /// says otherwise ([`crate::statement::Shown`]), and its edges are read
    /// among the shown symbols only.  0 = every symbol, the default; the
    /// server sets it per request (`?limit=`, else `--max-result-symbols`).
    pub symbol_cap: usize,
    /// How many instances of one symbol the notices of what a line did not
    /// ask read for a body elsewhere (unit BN,
    /// [`crate::statement::notices::LOOKED_FOR_A_BODY`]): past it, whether
    /// the symbol has one is not known, and nothing is said that needs it.
    pub looked_for_a_body: u64,
    /// How many reads the notices of what a line did not ask may still
    /// issue in this request (unit BN, one budget for every statement:
    /// [`crate::statement::notices::NOT_ASKED_READS`]).
    pub not_asked_reads: std::cell::Cell<usize>,
    /// How many references one such read looks at
    /// ([`crate::statement::notices::NOT_ASKED_REFERENCES`]).
    pub not_asked_references: u64,
}

/// Statement identity by `Rc` pointer: the key of [`ProbeFacts`], of the
/// compiled facts, and of `askl explain`'s value numbers.
pub fn statement_key<T>(statement: &std::rc::Rc<T>) -> usize {
    std::rc::Rc::as_ptr(statement) as usize
}

impl ExecutionContext {
    /// A context is always rooted in an explicit root-layer set (resolved
    /// per request via `Index::load_root_layers`) — visibility of persistent
    /// data is an allowlist, never ambient.
    pub fn new(roots: Vec<index::db_diesel::RootLayer>) -> Self {
        Self {
            registry: SelectorRegistry::new(),
            progress: Progress::default(),
            eph: EphContext::rooted(roots),
            layer_activations: Vec::new(),
            probe_cap: DEFAULT_PROBE_CAP,
            probes: ProbeFacts::default(),
            budgets: crate::plan::Budgets::default(),
            compiled: Default::default(),
            ir: None,
            symbol_cap: 0,
            looked_for_a_body: crate::statement::notices::LOOKED_FOR_A_BODY,
            not_asked_reads: std::cell::Cell::new(crate::statement::notices::NOT_ASKED_READS),
            not_asked_references: crate::statement::notices::NOT_ASKED_REFERENCES,
        }
    }

    /// The record of where the execution stands: a clone of it, the same
    /// record, read by whoever stops the execution while it is alive
    /// ([`Progress::within`]).
    pub fn progress(&self) -> Progress {
        self.progress.clone()
    }

    /// The execution answers the tree of `statement`, a top-level statement
    /// ([`Progress::working_on`]).
    pub fn working_on(&mut self, statement: &crate::statement::Statement) {
        self.progress.working_on(statement);
    }

    /// The trees are answered ([`Progress::working_on_the_whole_query`]).
    pub fn working_on_the_whole_query(&mut self) {
        self.progress.working_on_the_whole_query();
    }

    /// Where the statement in progress stands ([`Progress::statement_in_progress`]).
    pub fn statement_in_progress(&self) -> Option<Span> {
        self.progress.statement_in_progress()
    }

    /// The error of a time limit that ran out now ([`Progress::timeout_error`]).
    pub fn timeout_error(
        &self,
        query_text: &str,
        limit: std::time::Duration,
    ) -> pest::error::Error<crate::parser::Rule> {
        self.progress.timeout_error(query_text, limit)
    }
}

/// THE STATEMENT IN PROGRESS (units N8, N11): where an execution stands, so
/// that a time limit that runs out stands there, where every message about a
/// statement stands ([`Command::place`]).
///
/// It is the statement whose read is running: every piece of a statement's
/// work (its materialisation, its probes, its own read, the given rows of a
/// label use, a count, a compiled core's read and its read-backs, a stage,
/// an optional statement's read) is issued for that statement through
/// `sql_trace::issued_for`, which records it in flight
/// ([`index::db_diesel::sql_trace::ReadsInFlight`]) from its first poll
/// until it ends.  A compiled core's one read, which reads every statement of
/// the core, is issued for the core's root and stands there, as its error
/// does; each stage of a staged core is issued for, and stands at, the
/// statement it reads.  The work of one phase runs at once: when several
/// reads are in flight the one that STARTED FIRST is named, which is the
/// first in substatement pre-order of those still running.
///
/// When no read is running (between reads, while rows are applied) it is
/// the top-level statement whose tree the execution answers (`run_trees`);
/// once the trees are answered, and before the first, it is the whole query.
///
/// [`Command::place`]: crate::command::Command::place
#[derive(Clone, Default)]
pub struct Progress {
    reads: index::db_diesel::sql_trace::ReadsInFlight,
    at: Arc<Mutex<At>>,
}

#[derive(Default)]
struct At {
    /// The top-level statement whose tree is answered, if any.
    tree: Option<Span>,
    /// Where each statement of the query stands, by [`statement_key`]: what
    /// a read in flight, which names its statement by that key, stands at.
    places: HashMap<usize, Span>,
}

impl Progress {
    fn at(&self) -> std::sync::MutexGuard<'_, At> {
        self.at.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The reads in flight: installed around the execution
    /// ([`crate::statement::Statement::execute`]).
    pub fn reads(&self) -> &index::db_diesel::sql_trace::ReadsInFlight {
        &self.reads
    }

    /// The statements of the query, which reads are issued for.
    pub fn know(&self, statements: &[Rc<crate::statement::Statement>]) {
        let mut at = self.at();
        for statement in statements {
            at.places.insert(
                statement_key(statement),
                statement.command().place().clone(),
            );
        }
    }

    /// The execution answers the tree of `statement`, a top-level statement:
    /// where it stands when no read is in flight.
    pub fn working_on(&self, statement: &crate::statement::Statement) {
        self.at().tree = Some(statement.command().place().clone());
    }

    /// The trees are answered: what the execution does from here on (the
    /// notices, the lines, the answer) is for the whole query, so when no
    /// read is in flight it stands at the whole query again.
    pub fn working_on_the_whole_query(&self) {
        self.at().tree = None;
    }

    /// Where the statement in progress stands: the statement of the read in
    /// flight that started first, else the top-level statement whose tree is
    /// answered; `None` for the whole query.
    pub fn statement_in_progress(&self) -> Option<Span> {
        let at = self.at();
        self.reads
            .first()
            .and_then(|issuer| issuer.statement)
            .and_then(|key| at.places.get(&key).cloned())
            .or_else(|| at.tree.clone())
    }

    /// The error of an execution of `query_text` stopped now by the whole
    /// execution's time limit `limit`: it stands at the statement in
    /// progress ([`Self::statement_in_progress`]), and at the whole query
    /// when there is none.  Made while the execution is alive: once it is
    /// dropped no read is in flight.
    pub fn timeout_error(
        &self,
        query_text: &str,
        limit: std::time::Duration,
    ) -> pest::error::Error<crate::parser::Rule> {
        let span = self
            .statement_in_progress()
            .unwrap_or_else(|| Span::synthetic(query_text));
        pest::error::Error::new_from_span(
            pest::error::ErrorVariant::CustomError {
                message: format!(
                    "Query exceeded the {:?} time limit while executing this statement",
                    limit
                ),
            },
            span.as_pest_span(),
        )
    }

    /// Run `execution` (the one this record follows) for at most `limit`:
    /// its output, or, when the limit runs out first, the error of the time
    /// limit, made while the execution is still alive and its reads in
    /// flight, and only then dropped.  The execution is polled before the
    /// limit is asked, as `tokio::time::timeout` does.
    pub async fn within<F: Future>(
        &self,
        limit: std::time::Duration,
        query_text: &str,
        execution: F,
    ) -> Result<F::Output, pest::error::Error<crate::parser::Rule>> {
        first_of(execution, async {
            tokio::time::sleep(limit).await;
            self.timeout_error(query_text, limit)
        })
        .await
    }
}

/// Run `work` until it ends, or until `stop` does first: `work` is polled
/// before `stop` each time, and is dropped only after `stop` ended.
pub async fn first_of<F: Future, S: Future>(work: F, stop: S) -> Result<F::Output, S::Output> {
    let mut work = std::pin::pin!(work);
    let mut stop = std::pin::pin!(stop);
    std::future::poll_fn(|cx| {
        if let std::task::Poll::Ready(out) = work.as_mut().poll(cx) {
            return std::task::Poll::Ready(Ok(out));
        }
        stop.as_mut().poll(cx).map(Err)
    })
    .await
}
