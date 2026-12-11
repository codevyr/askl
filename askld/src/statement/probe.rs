//! Phase P of a statement tree: the cardinality probes, under tree-complete
//! visibility.
//!
//! Every eligible statement (anchored, all selectors fusable, not read
//! early) probes its fused predicate with the request's cap, once, on its
//! own words: bound by no neighbour.  A resolved outcome holds the
//! statement's EXACT current-instance set, all of it whatever its edges ask.
//!
//! Consumers: the plan (`crate::plan::Counts::own`), the reads by id of a
//! statement read by itself, the scope builders (a resolved neighbour
//! contributes ids instead of a condition the index would have to
//! materialise) and the notices.

use std::collections::HashMap;
use std::rc::Rc;

use index::db_diesel::sql_trace::{issued_for, Issuer, Step};
use index::db_diesel::{KeptSymbols, ProbeOutcome, Set, Whole};
use index::symbols::SymbolInstanceId;

use super::Statement;
use crate::cfg::ControlFlowGraph;
use crate::execution_context::{statement_key, ExecutionContext, ProbeActivation};
use crate::parser::Rule;

/// What the probes of one request have found.
///
/// Statements are named by identity ([`statement_key`]).  Written only by
/// [`wave_zero`]; read after it by the plan, the reads, the scope builders
/// and the notices.
#[derive(Debug, Default)]
pub struct ProbeFacts {
    /// Probe-resolved statements: statement identity → the exact
    /// instance-id set its probe resolved to, on its own words.
    resolved: HashMap<usize, Set<SymbolInstanceId, Whole>>,
    /// Probe-capped statements: the symbols the probe kept (unit U2b),
    /// the symbols step of the statement's own read at the same cap.
    kept: HashMap<usize, KeptSymbols>,
    /// Every cardinality probe made while executing this request, in
    /// statement order, resolved or capped.
    activations: Vec<ProbeActivation>,
}

impl ProbeFacts {
    /// The instances a probe resolved `statement` to, if one did.
    pub fn resolved(&self, statement: usize) -> Option<&Set<SymbolInstanceId, Whole>> {
        self.resolved.get(&statement)
    }

    /// The symbols a capped probe kept of `statement`, if one did.
    pub fn kept(&self, statement: usize) -> Option<&KeptSymbols> {
        self.kept.get(&statement)
    }

    /// Every probe made so far, in the order they were settled.
    pub fn activations(&self) -> &[ProbeActivation] {
        &self.activations
    }

    /// The same, taken out of the facts.
    pub fn into_activations(self) -> Vec<ProbeActivation> {
        self.activations
    }

    /// Record what one probe answered.
    fn settle(&mut self, statement: usize, statement_text: String, outcome: ProbeOutcome) {
        let resolved = match outcome {
            ProbeOutcome::Resolved(ids) => Some(ids),
            ProbeOutcome::Capped(kept) => {
                self.kept.insert(statement, kept);
                None
            }
        };
        self.activations.push(ProbeActivation {
            query_statement: statement_text,
            resolved: resolved.as_ref().map(Set::len),
            statement,
        });
        if let Some(ids) = resolved {
            self.resolved.insert(statement, ids);
        }
    }
}

/// Phase P of one tree, into `ctx.probes`: every eligible statement of the
/// tree alone, on its own words, concurrently.  What the plan reads
/// (`crate::plan::Counts::own`), so it runs whatever executor answers the
/// core.  The probes' SQL is issued for their positions among the request's
/// probes, in statement order.
pub(super) async fn wave_zero(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    staged: &[Rc<Statement>],
) -> Result<(), pest::error::Error<Rule>> {
    let index = &cfg.index;
    let (cap, eph) = (ctx.probe_cap, &ctx.eph);
    let settled = ctx.probes.activations().len();
    let probed: Vec<(&Rc<Statement>, _)> = staged
        .iter()
        .filter_map(|statement| Some((statement, statement.predicate().probe().cloned()?)))
        .collect();
    let futs = probed
        .iter()
        .enumerate()
        .map(|(position, (statement, predicate))| {
            let issuer = Issuer {
                statement: Some(statement_key(statement)),
                step: Step::Probe(settled + position),
            };
            issued_for(issuer, index.probe_instance_ids(predicate, cap, eph))
        });
    let outcomes = futures::future::join_all(futs).await;
    for ((statement, _), outcome) in probed.iter().zip(outcomes) {
        let outcome = outcome.map_err(|e| {
            pest::error::Error::new_from_span(
                pest::error::ErrorVariant::CustomError {
                    message: format!("cardinality probe failed: {e}"),
                },
                statement.command().span().as_pest_span(),
            )
        })?;
        let text = statement
            .command()
            .span()
            .as_pest_span()
            .as_str()
            .to_string();
        ctx.probes.settle(statement_key(statement), text, outcome);
    }
    Ok(())
}
