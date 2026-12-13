use std::collections::HashMap;
use std::rc::Rc;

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
    pub current_statement_span: Option<Span>,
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
            current_statement_span: None,
            eph: EphContext::rooted(roots),
            layer_activations: Vec::new(),
            probe_cap: DEFAULT_PROBE_CAP,
            probes: ProbeFacts::default(),
            budgets: crate::plan::Budgets::default(),
            compiled: Default::default(),
            ir: None,
            symbol_cap: 0,
        }
    }
}
