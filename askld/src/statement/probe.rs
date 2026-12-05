//! Phase P of a statement tree: the cardinality probes, under tree-complete
//! visibility.
//!
//! Wave 0: every eligible statement (anchored, all selectors fusable, not
//! read early) probes its fused predicate with the request's cap.  Resolved
//! outcomes hold the statement's EXACT current-instance set.
//!
//! Refinement rounds: statements still unresolved re-probe under semi-join
//! roles built from neighbours resolved in earlier rounds.  A neighbour
//! related by BOTH refs and has (the `{ }` default: either edge kind counts)
//! contributes one probe per relationship BRANCH, and the statement resolves
//! iff every branch combination resolves — the union of the combination
//! results is then exact under the either-edge semantics.
//!
//! Sound by monotonicity: a role is at least as permissive as the
//! edge-evidence relation the worklist later narrows by, and a neighbour's
//! resolved set is a superset of its final selection — so a
//! refinement-resolved set is a superset of the statement's final
//! selection, exact in composition.
//!
//! Consumers: Phase-R emission (fused statements fetch by id) and the scope
//! builders (a resolved neighbour contributes ids instead of a condition the
//! index would have to materialise — this is what keeps a broad container
//! from resolving a bare type predicate to millions of ids).
//!
//! The loop is [`run`]: the attempts of a round are decided by a pure
//! function of what is known ([`first_probes`] for wave 0, [`next_probes`]
//! for every later round), asked concurrently, and settled into the
//! request's [`ProbeFacts`].

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use index::db_diesel::sql_trace::{issued_for, Issuer, Step};
use index::db_diesel::{
    Drive, NodePredicate, ProbeNeighbour, ProbeOutcome, ProbeRole, Set, Test, Whole,
};
use index::edge::Edge;
use index::symbols::SymbolInstanceId;

use super::Statement;
use crate::cfg::ControlFlowGraph;
use crate::command::Command;
use crate::execution_context::{
    statement_key, Asked, BoundNeighbour, ExecutionContext, ProbeActivation, RoleKind, TieBreak,
};
use crate::hierarchy::Hierarchy;
use crate::parser::Rule;

/// The refinement rounds stop at the latest after this many rounds per
/// statement of the tree, plus [`BACKSTOP_ROUNDS`].  A backstop only: the
/// rounds reach their fixpoint (a round with no attempt) long before, since
/// no attempt is repeated on the same inputs and there are finitely many.
pub(crate) const BACKSTOP_ROUNDS_PER_STATEMENT: usize = 8;

/// The rounds a tree may refine for whatever its size (see
/// [`BACKSTOP_ROUNDS_PER_STATEMENT`]).
pub(crate) const BACKSTOP_ROUNDS: usize = 8;

/// The last refinement round a tree of `statements` staged statements may
/// run.
pub(crate) fn last_round(statements: usize) -> usize {
    statements * BACKSTOP_ROUNDS_PER_STATEMENT + BACKSTOP_ROUNDS
}

/// What the probes of one request have found, and what they have tried.
///
/// Statements are named by identity ([`statement_key`]).  Written only by
/// [`ProbeFacts::settle`], once per round; read by [`next_probes`] to decide
/// the next round, and after Phase P by the reads, the scope builders and
/// the notices.
#[derive(Debug, Default)]
pub struct ProbeFacts {
    /// Probe-resolved statements: statement identity → the exact
    /// instance-id set its probe resolved to.  Written by the probe phase
    /// (wave 0 and refinement rounds), read by the Phase-R emission (by-id
    /// fetch) and by the scope builders (a resolved neighbour contributes
    /// its ids instead of a condition the index would have to
    /// materialise).  Refinement-resolved sets are exact only *in
    /// composition* (predicate ∧ neighbour roles) — always a superset of
    /// the statement's final selection, which is what both consumers
    /// require.
    resolved: HashMap<usize, Set<SymbolInstanceId, Whole>>,
    /// For each probe-resolved statement, the neighbours its resolving
    /// probe was bound by: none for one that wave 0 resolved on its own
    /// words, else the statements whose rows were its roles or tests.
    ///
    /// A statement's rows in `resolved` were READ THROUGH the edges to these
    /// neighbours, so they already lack what the words on those edges
    /// passed over.  Through any other edge they are every row the statement
    /// can have, which is what `statement::passed_over` needs to read from
    /// when it asks what an edge's word passed over.
    through: HashMap<usize, Vec<usize>>,
    /// Every attempt made, by its input ([`AttemptKey`]), so an attempt is
    /// repeated only when a neighbour it did not have has resolved since.
    /// Kept for the whole request: a key names its statement, and a
    /// statement belongs to one tree, so a tree never meets another's.
    tried: HashSet<AttemptKey>,
    /// Every cardinality probe made while executing this request, in
    /// statement order: one per attempt, resolved or capped.
    activations: Vec<ProbeActivation>,
}

impl ProbeFacts {
    /// The instances a probe resolved `statement` to, if one did.
    pub fn resolved(&self, statement: usize) -> Option<&Set<SymbolInstanceId, Whole>> {
        self.resolved.get(&statement)
    }

    /// The neighbours the probe that resolved `statement` was bound by; `None`
    /// when no probe resolved it.
    pub fn through(&self, statement: usize) -> Option<&[usize]> {
        self.through.get(&statement).map(Vec::as_slice)
    }

    /// Every probe made so far, in the order they were settled.
    pub fn activations(&self) -> &[ProbeActivation] {
        &self.activations
    }

    /// The same, taken out of the facts.
    pub fn into_activations(self) -> Vec<ProbeActivation> {
        self.activations
    }

    /// Record what one round's attempts answered.  An attempt resolves iff
    /// EVERY branch resolved (ids unioned), else it capped; either way it is
    /// tried, and it records one activation.
    fn settle(&mut self, round: usize, answered: Vec<Answered>) {
        for answer in answered {
            let statement = answer.key.statement;
            self.tried.insert(answer.key);
            let mut ids: Vec<SymbolInstanceId> = Vec::new();
            let mut capped = false;
            for outcome in answer.outcomes {
                match outcome {
                    ProbeOutcome::Resolved(branch) => ids.extend(branch.into_ids()),
                    ProbeOutcome::Capped => capped = true,
                }
            }
            if capped {
                self.activations.push(ProbeActivation {
                    query_statement: answer.statement_text,
                    resolved: None,
                    round,
                    statement,
                    asked: answer.asked,
                });
            } else {
                let ids = Set::canonical(ids);
                self.activations.push(ProbeActivation {
                    query_statement: answer.statement_text,
                    resolved: Some(ids.len()),
                    round,
                    statement,
                    asked: answer.asked,
                });
                self.resolved.insert(statement, ids);
                self.through.entry(statement).or_insert(answer.through);
            }
        }
    }
}

/// How one probe of a statement is asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProbePlan {
    /// The statement's predicate, alone or with one neighbour bound in as a
    /// role.
    Roles(Vec<ProbeRole>),
    /// Between several resolved neighbours: one is walked, the others are
    /// tested per row.
    Between {
        driver: ProbeNeighbour,
        tested: Vec<ProbeNeighbour>,
    },
}

/// What an attempt is memoised by: its INPUT (which neighbours, how many
/// rows each, who walked).  Wave 0's attempts have no neighbour; every
/// refinement attempt has at least one, so the two never meet.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct AttemptKey {
    statement: usize,
    /// Which of `inputs` is walked; `0` when there is one.
    walker: usize,
    /// The neighbours bound, tightest first, each with its row count.
    inputs: Vec<(usize, usize)>,
}

/// One statement's attempt in a round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Attempt {
    /// The candidate it is about, by its position in the slice the attempt
    /// was decided from.
    candidate: usize,
    key: AttemptKey,
    /// The neighbours the attempt is bound by
    /// ([`ProbeFacts::through`] once it resolves).
    through: Vec<usize>,
    /// One probe per branch; the attempt resolves iff every one does.
    probes: Vec<ProbePlan>,
}

/// A statement the refinement rounds may re-probe, as [`next_probes`] sees
/// it: who it is, and its neighbours in the order they are considered (its
/// parent, then its children).
#[derive(Debug, Clone)]
pub(crate) struct Candidate {
    statement: usize,
    neighbours: Vec<Neighbour>,
}

/// A neighbour of a [`Candidate`], and the edge between them.
#[derive(Debug, Clone)]
pub(crate) struct Neighbour {
    statement: usize,
    /// The edge's row test: what the probe reads, as the side reads will.
    edge: Edge,
    /// The neighbour is the candidate's parent.
    parent_side: bool,
}

impl Candidate {
    fn of(statement: &Rc<Statement>) -> Self {
        let mut neighbours = Vec::new();
        if let Some(parent) = statement.parent().and_then(|p| p.upgrade()) {
            neighbours.push(Neighbour {
                statement: statement_key(&parent),
                edge: statement.edge_expr().row_test(),
                parent_side: true,
            });
        }
        for child in statement.children() {
            neighbours.push(Neighbour {
                statement: statement_key(&child),
                edge: child.edge_expr().row_test(),
                parent_side: false,
            });
        }
        Candidate {
            statement: statement_key(statement),
            neighbours,
        }
    }
}

/// What one attempt answered, for [`ProbeFacts::settle`].
struct Answered {
    key: AttemptKey,
    through: Vec<usize>,
    statement_text: String,
    asked: Asked,
    outcomes: Vec<ProbeOutcome>,
}

impl Attempt {
    /// How this attempt is asked, by its input ([`AttemptKey`]): the
    /// neighbours tightest first and who walks, in the order
    /// [`next_probes`] built its probes from them.
    fn asked(&self) -> Asked {
        let bound = |&(statement, rows): &(usize, usize)| BoundNeighbour { statement, rows };
        let inputs = &self.key.inputs;
        match inputs.len() {
            0 => Asked::Alone,
            1 => Asked::Role {
                neighbour: bound(&inputs[0]),
                kinds: self
                    .probes
                    .iter()
                    .flat_map(|plan| match plan {
                        ProbePlan::Roles(roles) => roles.as_slice(),
                        ProbePlan::Between { .. } => &[],
                    })
                    .map(|role| match role {
                        ProbeRole::RefsChildrenOf(..) | ProbeRole::RefsParentsOf(..) => {
                            RoleKind::References
                        }
                        ProbeRole::HasChildrenOf(..) | ProbeRole::HasParentsOf(..) => {
                            RoleKind::Containment
                        }
                    })
                    .collect(),
            },
            _ => Asked::Walk {
                driver: bound(&inputs[self.key.walker]),
                tested: inputs
                    .iter()
                    .enumerate()
                    .filter(|(at, _)| *at != self.key.walker)
                    .map(|(_, input)| bound(input))
                    .collect(),
            },
        }
    }
}

/// True when a statement may re-probe in a refinement round: every
/// selector is either fusable (its emission is the shared statement
/// query) or non-constraining (unit verbs, bare filter-only type
/// selectors — pure derive-path statements).  Layer-backed and label
/// statements have their own read semantics and never refine.
fn refinable(command: &Command) -> bool {
    command
        .selectors()
        .all(|s| s.fusable() || s.is_non_constraining_selector())
}

/// Wave 0: every candidate (`statements`, by identity) alone, on its own
/// words.
pub(crate) fn first_probes(statements: &[usize]) -> Vec<Attempt> {
    statements
        .iter()
        .enumerate()
        .map(|(candidate, &statement)| Attempt {
            candidate,
            key: AttemptKey {
                statement,
                walker: 0,
                inputs: Vec::new(),
            },
            // Resolved on its own words: bound by no neighbour.
            through: Vec::new(),
            probes: vec![ProbePlan::Roles(vec![])],
        })
        .collect()
}

/// The attempts of the next refinement round: at most one per candidate, in
/// candidate order.  Pure: what it reads is its arguments, and what it
/// changes is the tie order's generator, which a shuffled order draws from
/// once per candidate that has a resolved neighbour.
///
/// A statement still unresolved is probed again with resolved neighbours,
/// tightest first, and widened only after an attempt has actually capped:
///
///   1. the tightest neighbour alone, bound as a role (one probe per kind of
///      relation the edge accepts).  This is the common case, and one
///      neighbour is usually enough;
///   2. the two tightest: one is walked, the other tested per row
///      (`Index::drive`), then the other way round;
///   3. the three tightest, each walking in turn; and so on.
///
/// Composition is on demand because it only pays when one neighbour cannot
/// bound the statement: `mod("x") { { "spinlock_t" } }` has too many children
/// one way and too many parents the other.  It used to bind every neighbour
/// as a role and intersect them, which needed EACH role to fit its budget
/// alone -- so exactly that query stayed unresolved (amdgpu holds 46,500
/// instances, 15,000 declarations use spinlock_t, 134 are both).  An
/// intersection needs one side enumerated; the others are tests, and a test
/// of any size cannot make the answer "too many".
///
/// Sound for the same reason as before: a role or a test is at least as
/// permissive as the evidence the worklist later narrows by, and a
/// neighbour's resolved set is a superset of its final selection, so what a
/// probe resolves is a superset of the statement's final rows.  A capped
/// neighbour is absent by construction: it is not in
/// [`ProbeFacts::resolved`].
///
/// Each attempt is memoised by its INPUT ([`AttemptKey`]: which neighbours,
/// how many rows each, who walked), so an attempt is repeated only when a
/// neighbour it did not have has resolved since.
pub(crate) fn next_probes(
    candidates: &[Candidate],
    facts: &ProbeFacts,
    tie: &mut TieBreak,
) -> Vec<Attempt> {
    struct Resolved {
        statement: usize,
        roles: Vec<ProbeRole>,
        between: ProbeNeighbour,
    }
    let mut attempts = Vec::new();
    for (candidate, statement) in candidates.iter().enumerate() {
        let key = statement.statement;
        if facts.resolved.contains_key(&key) {
            continue;
        }
        // A resolved neighbour is all of its statement.
        let mut neighbours: Vec<Resolved> = Vec::new();
        for neighbour in &statement.neighbours {
            let Some(ids) = facts.resolved.get(&neighbour.statement) else {
                continue;
            };
            let (rel, parent_side) = (neighbour.edge, neighbour.parent_side);
            // The probe reads the references the edge's test admits, as the
            // side reads will.
            let mut roles = Vec::new();
            if let Some(test) = rel.refs() {
                roles.push(if parent_side {
                    ProbeRole::RefsChildrenOf(ids.clone(), test)
                } else {
                    ProbeRole::RefsParentsOf(ids.clone(), test)
                });
            }
            if rel.has() {
                roles.push(if parent_side {
                    ProbeRole::HasChildrenOf(ids.clone())
                } else {
                    ProbeRole::HasParentsOf(ids.clone())
                });
            }
            let between = if parent_side {
                ProbeNeighbour::parent(ids.clone(), rel)
            } else {
                ProbeNeighbour::child(ids.clone(), rel)
            };
            neighbours.push(Resolved {
                statement: neighbour.statement,
                roles,
                between,
            });
        }
        if neighbours.is_empty() {
            continue;
        }
        // Tightest first; neighbours with as many rows as each other in the
        // tie order (the sort is stable).
        tie.arrange(&mut neighbours);
        neighbours.sort_by_key(|n| n.between.len());

        // The first attempt not made yet, in the order above.
        let mut next: Option<(usize, AttemptKey)> = None;
        'attempts: for level in 1..=neighbours.len() {
            let inputs: Vec<(usize, usize)> = neighbours[..level]
                .iter()
                .map(|n| (n.statement, n.between.len()))
                .collect();
            let walkers = if level == 1 { 1 } else { level };
            for walker in 0..walkers {
                let attempt = AttemptKey {
                    statement: key,
                    walker,
                    inputs: inputs.clone(),
                };
                if !facts.tried.contains(&attempt) {
                    next = Some((level, attempt));
                    break 'attempts;
                }
            }
        }
        let Some((level, attempt)) = next else {
            continue;
        };
        let walker = attempt.walker;

        let through = neighbours[..level].iter().map(|n| n.statement).collect();
        let probes = if level == 1 {
            // One neighbour, one probe per kind: the statement resolves iff
            // every kind does, and the union of the results is exact under
            // the either-edge semantics.  An edge accepts containment or
            // references (`Edge` has no other value), so there is one.
            let roles = neighbours.swap_remove(0).roles;
            debug_assert!(!roles.is_empty(), "an edge accepts something");
            roles
                .into_iter()
                .map(|role| ProbePlan::Roles(vec![role]))
                .collect()
        } else {
            neighbours.truncate(level);
            let driver = neighbours.remove(walker).between;
            let tested = neighbours.into_iter().map(|n| n.between).collect();
            vec![ProbePlan::Between { driver, tested }]
        };
        attempts.push(Attempt {
            candidate,
            key: attempt,
            through,
            probes,
        });
    }
    attempts
}

/// A statement as it is probed: its predicate for this kind of round.
struct Probed {
    statement: Rc<Statement>,
    predicate: NodePredicate,
}

/// Ask one round's attempts concurrently.  Outcomes come back in attempt
/// order, each attempt's branches in their order; the first failure, in
/// that order, is the error.  `settled` is how many probes the request has
/// settled before this round: the attempts' positions among them follow,
/// in attempt order, and are what their SQL is issued for.
async fn ask(
    cfg: &ControlFlowGraph,
    probed: &[Probed],
    attempts: Vec<Attempt>,
    cap: usize,
    eph: &index::db_diesel::EphContext,
    settled: usize,
) -> Result<Vec<Answered>, pest::error::Error<Rule>> {
    let index = &cfg.index;
    let mut futs = Vec::new();
    let mut pending = Vec::new();
    for (position, attempt) in attempts.into_iter().enumerate() {
        let Probed {
            statement,
            predicate,
        } = &probed[attempt.candidate];
        let asked = attempt.asked();
        let branches = attempt.probes.len();
        let issuer = Issuer {
            statement: Some(statement_key(statement)),
            step: Step::Probe(settled + position),
        };
        for plan in attempt.probes {
            futs.push(issued_for(issuer, async move {
                match plan {
                    ProbePlan::Roles(roles) => {
                        index.probe_instance_ids(predicate, roles, cap, eph).await
                    }
                    ProbePlan::Between { driver, tested } => {
                        let drive = Drive::between(
                            predicate.clone(),
                            driver,
                            tested.into_iter().map(Test::Exists).collect(),
                            cap,
                        );
                        index.drive(&drive, eph).await
                    }
                }
            }));
        }
        pending.push((statement, attempt.key, attempt.through, asked, branches));
    }
    let mut results = futures::future::join_all(futs).await.into_iter();
    let mut answered = Vec::with_capacity(pending.len());
    for (statement, key, through, asked, branches) in pending {
        let mut outcomes = Vec::with_capacity(branches);
        for outcome in results.by_ref().take(branches) {
            outcomes.push(outcome.map_err(|e| {
                pest::error::Error::new_from_span(
                    pest::error::ErrorVariant::CustomError {
                        message: format!("cardinality probe failed: {e}"),
                    },
                    statement.command().span().as_pest_span(),
                )
            })?);
        }
        answered.push(Answered {
            key,
            through,
            statement_text: statement
                .command()
                .span()
                .as_pest_span()
                .as_str()
                .to_string(),
            asked,
            outcomes,
        });
    }
    Ok(answered)
}

/// Phase P of one tree is [`wave_zero`], then [`refine`] to fixpoint, into
/// `ctx.probes`.
///
/// Wave 0 of Phase P: every eligible statement of the tree alone, on its own
/// words.  What the plan reads (`crate::plan::Counts::own`), so it runs
/// whatever executor answers the core.
pub(super) async fn wave_zero(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    staged: &[Rc<Statement>],
) -> Result<(), pest::error::Error<Rule>> {
    let alone: Vec<Probed> = staged
        .iter()
        .filter_map(|statement| {
            Some(Probed {
                statement: statement.clone(),
                predicate: statement.predicate().probe().cloned()?,
            })
        })
        .collect();
    let keys: Vec<usize> = alone.iter().map(|p| statement_key(&p.statement)).collect();
    let answered = ask(
        cfg,
        &alone,
        first_probes(&keys),
        ctx.probe_cap,
        &ctx.eph,
        ctx.probes.activations().len(),
    )
    .await?;
    ctx.probes.settle(0, answered);
    Ok(())
}

/// The refinement rounds of Phase P, to fixpoint, after [`wave_zero`].
///
/// `compiled` are the statements (by identity) of the tree's cores the
/// compiled core answers (unit A4c, the switch of A4 on; empty with it
/// off): they are not refined.  A refinement round only resolves a
/// statement for the worklist, and the compiled read resolves those
/// statements instead, from the plan, which reads wave 0 alone.  They are
/// not candidates; they stay neighbours of the others with what wave 0
/// resolved them to.  With the switch on it holds the optional statements
/// too, which are read once from their neighbours' final rows (unit O1c),
/// except those around an edge narrowed to a role word
/// ([`super::compiled::TreePlan::not_refined`]).
pub(super) async fn refine(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    staged: &[Rc<Statement>],
    compiled: &HashSet<usize>,
) -> Result<(), pest::error::Error<Rule>> {
    // Refinement rounds, to fixpoint.  Who may refine, its predicate and its
    // neighbours are fixed for the tree; what has resolved is not.
    //
    // Fused statements re-probe their wave-0 predicate (unconstrained
    // selectors like `all` fold to TRUE there, which the honest-OR scope
    // condition cannot express); otherwise the scope condition; otherwise —
    // for pure derive-path statements (all selectors non-constraining, e.g.
    // `func { }`, whose bare type selector is not even a selector) — the
    // filter conjunction the derive path itself
    // applies.
    //
    // A statement with no predicate at all (a bare `{ }` with no filter in
    // force) admits everything, and is probed with exactly that: its
    // neighbours' roles are the whole question.  It used to be skipped, so
    // whether the middle of `A { { C } }` was ever probed depended on a
    // `project(...)` having been written somewhere above it.
    let refining: Vec<Probed> = staged
        .iter()
        .filter(|statement| refinable(statement.command()))
        .filter(|statement| !compiled.contains(&statement_key(statement)))
        .filter_map(|statement| {
            Some(Probed {
                statement: statement.clone(),
                predicate: statement.predicate().refinement().cloned()?,
            })
        })
        .collect();
    let candidates: Vec<Candidate> = refining
        .iter()
        .map(|p| Candidate::of(&p.statement))
        .collect();
    for round in 1..=last_round(staged.len()) {
        let attempts = next_probes(&candidates, &ctx.probes, &mut ctx.tie_break);
        if attempts.is_empty() {
            break;
        }
        let answered = ask(
            cfg,
            &refining,
            attempts,
            ctx.probe_cap,
            &ctx.eph,
            ctx.probes.activations().len(),
        )
        .await?;
        // Deliberately no stop when a round resolves nothing.  A round that
        // resolves nothing is exactly when the next attempt is worth making.
        // Emptiness of the next round is the real fixpoint: no attempt is
        // repeated on the same inputs, and there are finitely many, so the
        // loop ends.
        ctx.probes.settle(round, answered);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execution_context::TieOrder;
    use index::edge::RefTest;

    fn ids(n: i64, from: i64) -> Set<SymbolInstanceId, Whole> {
        Set::canonical((from..from + n).map(SymbolInstanceId::new))
    }

    /// A probe resolved `statement` to `n` instances, numbered from `from`.
    fn resolve(facts: &mut ProbeFacts, statement: usize, n: i64, from: i64) {
        let answered = Answered {
            key: AttemptKey {
                statement,
                walker: 0,
                inputs: Vec::new(),
            },
            through: Vec::new(),
            statement_text: format!("s{statement}"),
            asked: Asked::Alone,
            outcomes: vec![ProbeOutcome::Resolved(ids(n, from))],
        };
        facts.settle(0, vec![answered]);
    }

    /// Every attempt of the round capped.
    fn cap_all(facts: &mut ProbeFacts, round: usize, attempts: Vec<Attempt>) {
        let answered = attempts
            .into_iter()
            .map(|a| Answered {
                asked: a.asked(),
                outcomes: a.probes.iter().map(|_| ProbeOutcome::Capped).collect(),
                key: a.key,
                through: a.through,
                statement_text: String::new(),
            })
            .collect();
        facts.settle(round, answered);
    }

    fn parent(statement: usize, edge: Edge) -> Neighbour {
        Neighbour {
            statement,
            edge,
            parent_side: true,
        }
    }

    fn child(statement: usize, edge: Edge) -> Neighbour {
        Neighbour {
            statement,
            edge,
            parent_side: false,
        }
    }

    fn candidate(statement: usize, neighbours: Vec<Neighbour>) -> Candidate {
        Candidate {
            statement,
            neighbours,
        }
    }

    fn as_written() -> TieBreak {
        TieBreak::new(TieOrder::AsWritten)
    }

    #[test]
    fn wave_zero_probes_every_candidate_alone() {
        let attempts = first_probes(&[7, 9]);
        assert_eq!(attempts.len(), 2);
        for (i, (attempt, statement)) in attempts.iter().zip([7, 9]).enumerate() {
            assert_eq!(attempt.candidate, i);
            assert_eq!(attempt.key.statement, statement);
            assert!(attempt.key.inputs.is_empty());
            assert!(attempt.through.is_empty());
            assert_eq!(attempt.probes, vec![ProbePlan::Roles(vec![])]);
        }
    }

    #[test]
    fn a_statement_with_no_resolved_neighbour_is_not_probed() {
        let mut facts = ProbeFacts::default();
        // 2 capped in wave 0: it is absent, as if it were not there.
        cap_all(&mut facts, 0, first_probes(&[2]));
        let candidates = [candidate(
            1,
            vec![parent(2, Edge::ALL), child(3, Edge::HAS)],
        )];
        assert!(next_probes(&candidates, &facts, &mut as_written()).is_empty());
    }

    #[test]
    fn a_resolved_statement_is_not_probed_again() {
        let mut facts = ProbeFacts::default();
        resolve(&mut facts, 1, 1, 100);
        resolve(&mut facts, 2, 1, 200);
        let candidates = [candidate(1, vec![parent(2, Edge::ALL)])];
        assert!(next_probes(&candidates, &facts, &mut as_written()).is_empty());
    }

    #[test]
    fn the_tightest_neighbour_is_bound_alone_first_one_probe_per_kind() {
        let mut facts = ProbeFacts::default();
        resolve(&mut facts, 2, 3, 200);
        resolve(&mut facts, 3, 1, 300);
        let candidates = [candidate(
            1,
            vec![parent(2, Edge::ALL), child(3, Edge::ALL)],
        )];
        let attempts = next_probes(&candidates, &facts, &mut as_written());
        assert_eq!(
            attempts,
            vec![Attempt {
                candidate: 0,
                key: AttemptKey {
                    statement: 1,
                    walker: 0,
                    inputs: vec![(3, 1)],
                },
                through: vec![3],
                probes: vec![
                    ProbePlan::Roles(vec![ProbeRole::RefsParentsOf(ids(1, 300), RefTest::EVERY)]),
                    ProbePlan::Roles(vec![ProbeRole::HasParentsOf(ids(1, 300))]),
                ],
            }]
        );
    }

    #[test]
    fn a_parent_is_bound_as_what_holds_or_refers_to_the_statement() {
        let mut facts = ProbeFacts::default();
        resolve(&mut facts, 2, 2, 200);
        let candidates = [candidate(1, vec![parent(2, Edge::HAS)])];
        let attempts = next_probes(&candidates, &facts, &mut as_written());
        assert_eq!(attempts.len(), 1);
        assert_eq!(
            attempts[0].probes,
            vec![ProbePlan::Roles(vec![ProbeRole::HasChildrenOf(ids(
                2, 200
            ))])]
        );
    }

    #[test]
    fn widening_comes_only_after_a_cap_and_then_each_walks_in_turn() {
        let mut facts = ProbeFacts::default();
        resolve(&mut facts, 2, 3, 200);
        resolve(&mut facts, 3, 1, 300);
        resolve(&mut facts, 4, 2, 400);
        let candidates = [candidate(
            1,
            vec![
                parent(2, Edge::ALL),
                child(3, Edge::ALL),
                child(4, Edge::HAS),
            ],
        )];
        let mut tie = as_written();
        let mut seen = Vec::new();
        for round in 1..=10 {
            let attempts = next_probes(&candidates, &facts, &mut tie);
            if attempts.is_empty() {
                break;
            }
            assert_eq!(attempts.len(), 1, "round {round}");
            let attempt = &attempts[0];
            seen.push((
                attempt.key.walker,
                attempt.through.clone(),
                attempt.probes.clone(),
            ));
            cap_all(&mut facts, round, attempts);
        }
        let n2 = || ProbeNeighbour::parent(ids(3, 200), Edge::ALL);
        let n3 = || ProbeNeighbour::child(ids(1, 300), Edge::ALL);
        let n4 = || ProbeNeighbour::child(ids(2, 400), Edge::HAS);
        let between = |driver: ProbeNeighbour, tested: Vec<ProbeNeighbour>| {
            vec![ProbePlan::Between { driver, tested }]
        };
        assert_eq!(
            seen,
            vec![
                // The tightest alone.
                (
                    0,
                    vec![3],
                    vec![
                        ProbePlan::Roles(vec![ProbeRole::RefsParentsOf(
                            ids(1, 300),
                            RefTest::EVERY
                        )]),
                        ProbePlan::Roles(vec![ProbeRole::HasParentsOf(ids(1, 300))]),
                    ]
                ),
                // The two tightest: each walks in turn.
                (0, vec![3, 4], between(n3(), vec![n4()])),
                (1, vec![3, 4], between(n4(), vec![n3()])),
                // The three: each walks in turn, the others tested.
                (0, vec![3, 4, 2], between(n3(), vec![n4(), n2()])),
                (1, vec![3, 4, 2], between(n4(), vec![n3(), n2()])),
                (2, vec![3, 4, 2], between(n2(), vec![n3(), n4()])),
            ]
        );
    }

    /// What an attempt says it was asked with names the neighbours its
    /// probes were built from, the walked one as the driver, the others as
    /// the tests, in the order of its plan.
    #[test]
    fn an_attempt_says_how_it_was_asked() {
        let mut facts = ProbeFacts::default();
        resolve(&mut facts, 2, 3, 200);
        resolve(&mut facts, 3, 1, 300);
        resolve(&mut facts, 4, 2, 400);
        let candidates = [candidate(
            1,
            vec![
                parent(2, Edge::ALL),
                child(3, Edge::ALL),
                child(4, Edge::HAS),
            ],
        )];
        let bound = |statement, rows| BoundNeighbour { statement, rows };
        let mut tie = as_written();
        let mut said = Vec::new();
        for round in 1..=10 {
            let attempts = next_probes(&candidates, &facts, &mut tie);
            if attempts.is_empty() {
                break;
            }
            for attempt in &attempts {
                // A walk's plan and what it says agree on who walks.
                if let (
                    [ProbePlan::Between { driver, tested }],
                    Asked::Walk {
                        driver: says,
                        tested: say,
                    },
                ) = (attempt.probes.as_slice(), attempt.asked())
                {
                    assert_eq!(driver.len(), says.rows);
                    let lens: Vec<usize> = tested.iter().map(|t| t.len()).collect();
                    let rows: Vec<usize> = say.iter().map(|t| t.rows).collect();
                    assert_eq!(lens, rows);
                }
                said.push(attempt.asked());
            }
            cap_all(&mut facts, round, attempts);
        }
        assert_eq!(
            said,
            vec![
                Asked::Role {
                    neighbour: bound(3, 1),
                    kinds: vec![RoleKind::References, RoleKind::Containment],
                },
                Asked::Walk {
                    driver: bound(3, 1),
                    tested: vec![bound(4, 2)],
                },
                Asked::Walk {
                    driver: bound(4, 2),
                    tested: vec![bound(3, 1)],
                },
                Asked::Walk {
                    driver: bound(3, 1),
                    tested: vec![bound(4, 2), bound(2, 3)],
                },
                Asked::Walk {
                    driver: bound(4, 2),
                    tested: vec![bound(3, 1), bound(2, 3)],
                },
                Asked::Walk {
                    driver: bound(2, 3),
                    tested: vec![bound(3, 1), bound(4, 2)],
                },
            ]
        );
        assert_eq!(first_probes(&[7])[0].asked(), Asked::Alone);
    }

    #[test]
    fn an_attempt_that_resolves_stops_the_widening() {
        let mut facts = ProbeFacts::default();
        resolve(&mut facts, 2, 3, 200);
        resolve(&mut facts, 3, 1, 300);
        let candidates = [candidate(
            1,
            vec![parent(2, Edge::ALL), child(3, Edge::HAS)],
        )];
        let attempts = next_probes(&candidates, &facts, &mut as_written());
        assert_eq!(attempts.len(), 1);
        let attempt = attempts.into_iter().next().unwrap();
        let answered = Answered {
            asked: attempt.asked(),
            key: attempt.key,
            through: attempt.through,
            statement_text: "s1".to_string(),
            outcomes: vec![ProbeOutcome::Resolved(ids(4, 100))],
        };
        facts.settle(1, vec![answered]);
        assert_eq!(facts.resolved(1), Some(&ids(4, 100)));
        assert_eq!(facts.through(1), Some(&[3][..]));
        assert!(next_probes(&candidates, &facts, &mut as_written()).is_empty());
    }

    #[test]
    fn an_attempt_is_repeated_only_when_a_neighbour_it_did_not_have_has_resolved() {
        let mut facts = ProbeFacts::default();
        resolve(&mut facts, 3, 5, 300);
        let candidates = [candidate(
            1,
            vec![parent(2, Edge::HAS), child(3, Edge::HAS)],
        )];
        let mut tie = as_written();
        let first = next_probes(&candidates, &facts, &mut tie);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].through, vec![3]);
        cap_all(&mut facts, 1, first);
        // Nothing new: nothing is asked again.
        assert!(next_probes(&candidates, &facts, &mut tie).is_empty());

        // A looser neighbour resolves: the tightest alone was tried, so the
        // two together are next.
        resolve(&mut facts, 2, 9, 200);
        let second = next_probes(&candidates, &facts, &mut tie);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].through, vec![3, 2]);
        assert_eq!(second[0].key.walker, 0);
    }

    #[test]
    fn a_tighter_neighbour_that_resolves_is_bound_alone() {
        let mut facts = ProbeFacts::default();
        resolve(&mut facts, 3, 5, 300);
        let candidates = [candidate(
            1,
            vec![parent(2, Edge::HAS), child(3, Edge::HAS)],
        )];
        let mut tie = as_written();
        let first = next_probes(&candidates, &facts, &mut tie);
        cap_all(&mut facts, 1, first);
        resolve(&mut facts, 2, 1, 200);
        let second = next_probes(&candidates, &facts, &mut tie);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].through, vec![2]);
        assert_eq!(second[0].key.inputs, vec![(2, 1)]);
    }

    #[test]
    fn every_candidate_gets_its_own_attempt_in_order() {
        let mut facts = ProbeFacts::default();
        resolve(&mut facts, 10, 1, 100);
        let candidates = [
            candidate(1, vec![parent(10, Edge::HAS)]),
            candidate(2, vec![parent(99, Edge::HAS)]),
            candidate(3, vec![parent(10, Edge::HAS)]),
        ];
        let attempts = next_probes(&candidates, &facts, &mut as_written());
        let who: Vec<(usize, usize)> = attempts
            .iter()
            .map(|a| (a.candidate, a.key.statement))
            .collect();
        assert_eq!(who, vec![(0, 1), (2, 3)]);
    }

    #[test]
    fn neighbours_of_equal_size_come_in_the_tie_order() {
        let mut facts = ProbeFacts::default();
        resolve(&mut facts, 2, 2, 200);
        resolve(&mut facts, 3, 2, 300);
        resolve(&mut facts, 4, 2, 400);
        let candidates = [candidate(
            1,
            vec![
                parent(2, Edge::HAS),
                child(3, Edge::HAS),
                child(4, Edge::HAS),
            ],
        )];
        let first = |order| {
            next_probes(&candidates, &facts, &mut TieBreak::new(order))[0]
                .through
                .clone()
        };
        assert_eq!(first(TieOrder::AsWritten), vec![2]);
        assert_eq!(first(TieOrder::Reversed), vec![4]);

        // The memo key names the neighbours in that order too: what was
        // tried under one order is a different input under another.
        let mut tie = TieBreak::new(TieOrder::Reversed);
        let mut facts_reversed = ProbeFacts::default();
        for (s, from) in [(2, 200), (3, 300), (4, 400)] {
            resolve(&mut facts_reversed, s, 2, from);
        }
        let first_reversed = next_probes(&candidates, &facts_reversed, &mut tie);
        cap_all(&mut facts_reversed, 1, first_reversed);
        let second = next_probes(&candidates, &facts_reversed, &mut tie);
        assert_eq!(second[0].through, vec![4, 3]);
    }

    #[test]
    fn a_shuffled_tie_order_draws_only_for_statements_with_neighbours() {
        // The generator is shared by every tie of the execution, so which
        // statements draw from it is part of the order.
        let mut facts = ProbeFacts::default();
        for (s, from) in [(2, 200), (3, 300), (4, 400)] {
            resolve(&mut facts, s, 2, from);
        }
        let with = [
            candidate(9, vec![parent(99, Edge::HAS)]),
            candidate(
                1,
                vec![
                    parent(2, Edge::HAS),
                    child(3, Edge::HAS),
                    child(4, Edge::HAS),
                ],
            ),
        ];
        let without = [with[1].clone()];
        for seed in 1..20 {
            let a = next_probes(&with, &facts, &mut TieBreak::new(TieOrder::Shuffled(seed)));
            let b = next_probes(
                &without,
                &facts,
                &mut TieBreak::new(TieOrder::Shuffled(seed)),
            );
            assert_eq!(a[0].through, b[0].through, "seed {seed}");
        }
    }

    #[test]
    fn settling_resolves_an_attempt_only_when_every_branch_resolved() {
        let mut facts = ProbeFacts::default();
        let key = |statement| AttemptKey {
            statement,
            walker: 0,
            inputs: vec![(9, 1)],
        };
        facts.settle(
            2,
            vec![
                Answered {
                    key: key(1),
                    through: vec![9],
                    statement_text: "a".to_string(),
                    asked: Asked::Alone,
                    outcomes: vec![
                        ProbeOutcome::Resolved(ids(2, 10)),
                        ProbeOutcome::Resolved(ids(2, 11)),
                    ],
                },
                Answered {
                    key: key(2),
                    through: vec![9],
                    statement_text: "b".to_string(),
                    asked: Asked::Alone,
                    outcomes: vec![ProbeOutcome::Resolved(ids(2, 10)), ProbeOutcome::Capped],
                },
            ],
        );
        assert_eq!(facts.resolved(1), Some(&ids(3, 10)));
        assert_eq!(facts.through(1), Some(&[9][..]));
        assert_eq!(facts.resolved(2), None);
        assert_eq!(facts.through(2), None);
        let activations: Vec<(&str, Option<usize>, usize)> = facts
            .activations()
            .iter()
            .map(|a| (a.query_statement.as_str(), a.resolved, a.round))
            .collect();
        assert_eq!(activations, vec![("a", Some(3), 2), ("b", None, 2)]);
        assert!(facts.tried.contains(&key(1)) && facts.tried.contains(&key(2)));
    }

    #[test]
    fn the_backstop_grows_with_the_tree() {
        assert_eq!(last_round(0), BACKSTOP_ROUNDS);
        assert_eq!(
            last_round(3),
            3 * BACKSTOP_ROUNDS_PER_STATEMENT + BACKSTOP_ROUNDS
        );
    }
}
