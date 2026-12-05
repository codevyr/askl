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

    pub fn for_each_selector<'a, S, F>(&self, selectors: S, mut f: F)
    where
        S: 'a + Iterator<Item = &'a dyn Selector>,
        F: FnMut(&dyn Selector, &SelectorState),
    {
        for selector in selectors {
            let entry = self
                .0
                .get(&selector.id())
                .expect("Selector should have been added");
            f(selector, entry);
        }
    }

    /// The selections contributing to one statement, in selector order,
    /// borrowed rather than cloned.
    ///
    /// Applies the same accumulation rule as [`crate::statement::Statement::
    /// get_selection`]: a selector that has no selection RESETS the
    /// accumulation (the statement is not ready), and a later selector with
    /// one starts it again.  `None` means the statement has no selection;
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
    /// Which probe wave produced this: `0` = the unconstrained wave-0
    /// probe, `n > 0` = the n-th semi-join refinement round (the probe ran
    /// under roles from neighbours resolved in earlier rounds).
    pub round: usize,
    /// The probed statement, by identity ([`statement_key`]).
    pub statement: usize,
    /// How it was asked: the attempt's input, as it was memoised.
    pub asked: Asked,
}

/// How one probe attempt was asked: what it was bound by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// On the statement's own words, bound by no neighbour (wave 0).
    Alone,
    /// One resolved neighbour bound in as a role: one probe per kind of
    /// relation the edge accepts, the attempt resolving iff each does.
    Role {
        neighbour: BoundNeighbour,
        kinds: Vec<RoleKind>,
    },
    /// Several resolved neighbours: one walked, the others tested per row.
    Walk {
        driver: BoundNeighbour,
        tested: Vec<BoundNeighbour>,
    },
}

/// A resolved neighbour a probe was bound by: its statement, by identity,
/// and how many instances it had resolved to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundNeighbour {
    pub statement: usize,
    pub rows: usize,
}

/// Which relation a role reads through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleKind {
    References,
    Containment,
}

/// How the executor orders items that are equally ready: statements the
/// worklist could take next with the same priority, the dependents one
/// statement notifies, the resolved neighbours of a probe with the same row
/// count.  Nothing proves the answer independent of this order, so it is a
/// setting of the execution rather than an accident of `Vec` positions: a
/// test can run the same query under another order and compare.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TieOrder {
    /// The order the items are held in, which is the order before this
    /// setting existed.
    #[default]
    AsWritten,
    /// The opposite end of each tie.
    Reversed,
    /// A pseudo-random order determined by the seed.
    Shuffled(u64),
}

impl std::str::FromStr for TieOrder {
    type Err = String;

    /// `as-written`, `reverse`, or `shuffle:<seed>`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "as-written" => Ok(TieOrder::AsWritten),
            "reverse" => Ok(TieOrder::Reversed),
            _ => match s.strip_prefix("shuffle:").map(str::parse::<u64>) {
                Some(Ok(seed)) => Ok(TieOrder::Shuffled(seed)),
                _ => Err(format!(
                    "tie order {s:?}: expected `as-written`, `reverse` or `shuffle:<seed>`"
                )),
            },
        }
    }
}

/// A [`TieOrder`] in use: the shuffle's generator state lives here, so the
/// sequence of choices is a function of the seed and of the order the
/// executor asks.
#[derive(Clone, Debug)]
pub struct TieBreak {
    order: TieOrder,
    state: u64,
}

impl TieBreak {
    pub fn new(order: TieOrder) -> Self {
        let state = match order {
            TieOrder::Shuffled(seed) => seed,
            TieOrder::AsWritten | TieOrder::Reversed => 0,
        };
        Self { order, state }
    }

    pub fn order(&self) -> TieOrder {
        self.order
    }

    /// SplitMix64: small, and enough to scatter the choices of a test run.
    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Which of `n` tied items, in the order they are held, to take.
    pub fn pick(&mut self, n: usize) -> usize {
        debug_assert!(n > 0);
        match self.order {
            TieOrder::AsWritten => 0,
            TieOrder::Reversed => n - 1,
            TieOrder::Shuffled(_) => (self.next() % n as u64) as usize,
        }
    }

    /// Put items that are about to be ordered by a stable sort into the tie
    /// order, so that the sort's ties come out in it.
    pub fn arrange<T>(&mut self, items: &mut [T]) {
        match self.order {
            TieOrder::AsWritten => {}
            TieOrder::Reversed => items.reverse(),
            TieOrder::Shuffled(_) => {
                for i in (1..items.len()).rev() {
                    let j = self.pick(i + 1);
                    items.swap(i, j);
                }
            }
        }
    }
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
    /// The order equally ready items are taken in (see [`TieOrder`]); the
    /// default is the order they are held in.
    pub tie_break: TieBreak,
    /// The statements the worklist took, in the order it took them, each by
    /// the start of its command's span: what a test compares to see that a
    /// tie order reached the worklist.
    pub worklist_taken: Vec<usize>,
    /// The budgets the plan is placed under ([`crate::plan::Budgets`]): the
    /// defaults unless a caller sets them.  Read by `askl explain`; nothing
    /// in the execution reads them yet (unit A4 will).
    pub budgets: crate::plan::Budgets,
    /// THE SWITCH OF UNIT A4, ON by default since unit A6: with it on, every
    /// core of two or more statements whose form the compiler takes is answered
    /// by `compile_core` (nested tests from the plan's root,
    /// [`crate::statement::compiled`]) instead of the worklist's notifications;
    /// the worklist still derives the optional statements from what the
    /// compiled core kept.  With it off nothing of that code runs and the
    /// worklist answers every core.  Set by the server from `--compile-core
    /// on|off` / `ASKL_COMPILE_CORE=on|off`; the off value goes away with the
    /// worklist (unit A7).
    pub compile_core: bool,
    /// What the compiled cores read and kept, and what the stages of a core
    /// too big for one read found: for `askl explain` and the tests.  Empty
    /// with the switch off, but for the layers each statement made, which
    /// the reference evaluator reads under either executor (unit L1).
    pub compiled: crate::statement::compiled::CompiledFacts,
    /// The IR the execution started from, as [`crate::plan::build::of_query`]
    /// built it from the parse: for `askl explain`, which prints it as the
    /// IR part.  `None` until the execution starts, and for a query refused
    /// before its IR.
    pub ir: Option<crate::plan::Ir>,
}

/// Key for [`ProbeFacts`]: statement identity by `Rc` pointer.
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
            tie_break: TieBreak::new(TieOrder::default()),
            worklist_taken: Vec::new(),
            budgets: crate::plan::Budgets::default(),
            compile_core: true,
            compiled: Default::default(),
            ir: None,
        }
    }
}

#[cfg(test)]
mod tie_order_tests {
    use super::{TieBreak, TieOrder};

    #[test]
    fn the_default_tie_order_is_the_order_as_written() {
        assert_eq!(TieOrder::default(), TieOrder::AsWritten);
        let mut tie = TieBreak::new(TieOrder::default());
        for n in 1..8 {
            assert_eq!(tie.pick(n), 0, "first of {n}");
        }
        let mut items = vec![1, 2, 3, 4];
        tie.arrange(&mut items);
        assert_eq!(items, vec![1, 2, 3, 4]);
    }

    #[test]
    fn the_reversed_tie_order_takes_the_last() {
        let mut tie = TieBreak::new(TieOrder::Reversed);
        for n in 1..8 {
            assert_eq!(tie.pick(n), n - 1, "last of {n}");
        }
        let mut items = vec![1, 2, 3, 4];
        tie.arrange(&mut items);
        assert_eq!(items, vec![4, 3, 2, 1]);
    }

    #[test]
    fn a_shuffled_tie_order_is_a_function_of_its_seed() {
        let draws = |seed: u64| {
            let mut tie = TieBreak::new(TieOrder::Shuffled(seed));
            let picks: Vec<usize> = (1..40).map(|n| tie.pick(n)).collect();
            let mut items: Vec<usize> = (0..16).collect();
            tie.arrange(&mut items);
            (picks, items)
        };
        for seed in [1, 2, 3] {
            let (picks, items) = draws(seed);
            assert_eq!((picks.clone(), items.clone()), draws(seed), "seed {seed}");
            for (n, pick) in (1..40).zip(&picks) {
                assert!(*pick < n, "seed {seed}: {pick} of {n}");
            }
            assert!(picks.iter().any(|&p| p != 0), "seed {seed} never moves");
            let mut sorted = items.clone();
            sorted.sort_unstable();
            assert_eq!(sorted, (0..16).collect::<Vec<_>>(), "a permutation");
            assert_ne!(items, (0..16).collect::<Vec<_>>(), "seed {seed} shuffles");
        }
        assert_ne!(draws(1), draws(2));
    }

    #[test]
    fn a_tie_order_is_read_from_its_name() {
        assert_eq!("as-written".parse(), Ok(TieOrder::AsWritten));
        assert_eq!("reverse".parse(), Ok(TieOrder::Reversed));
        assert_eq!("shuffle:7".parse(), Ok(TieOrder::Shuffled(7)));
        assert!("shuffle:x".parse::<TieOrder>().is_err());
        assert!("sideways".parse::<TieOrder>().is_err());
    }
}
