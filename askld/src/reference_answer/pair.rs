//! THE PAIR TEST in the reference evaluator (unit PA1; `DECISIONS.md` "The
//! pair test", §4j working choice 3; the module doc's point 3).
//!
//! A relationship expression with `and` or `not` (`calls and writes`, `refs
//! and not calls`, `has and not refs`, a bare `not calls`) is true of a PAIR:
//! one thing of the parent, over the places of it that start the line
//! (point 8: an instance with a body; under `symbol`, every instance of a
//! symbol that has one; a container, all its places), and one TARGET SYMBOL,
//! judged over ALL the lines between them.  The pair's facts are summarised
//! ([`PairSummary`]): a containment fact when a place holds an instance of
//! the symbol, and what each reference row from a place to the symbol
//! states.  The expression is decided on the summary as written
//! ([`EdgeAst::eval`]), in three values: a role no line states is unknown
//! where some reference of the pair states no role.
//!
//! **Kept or shown only on what is known**: a pair counts where the
//! expression is true; an unknown pair counts only where its being there
//! keeps nothing (the sign law of point 9, with `not` on a word as one more
//! sign, which [`Kleene`]'s `not` already is: it swaps the sure and the
//! possible).  So `possible` is the line's sign ([`super::Evaluation::line_edge`]'s
//! condition): a `no` line under an even number of `no`, or a required line
//! under an odd number.
//!
//! A pair is judged on all its lines at any depth inside its places; a
//! listing that lists one level (`nested`) chooses which of the pair's rows
//! are SHOWN, from the lines one level down, never what the pair is (case
//! 29: `has` is at any depth everywhere).
//!
//! WHICH ROWS A TRUE PAIR SHOWS: the target symbol's rows as a line of each
//! positive word of the expression shows them today, a reference word every
//! row of the symbol (a reference names a symbol) and `has` the instances
//! the parent holds; a conjunction shows what all its positive words show
//! (with `has` beside a reference word: the held instances, the rows both
//! show), a disjunction what any of its true conjunctions shows, and a
//! conjunction with no positive word (`not calls`) what the pair's own
//! lines show (every row of the symbol where a reference relates them, the
//! held instances where only containment does).

use super::data::{FixtureData, Inst};
use super::{contains, Evaluation, Reached};
use index::edge::{EdgeAtom, Kleene, PairExpr, PairSummary};
use std::collections::HashMap;

/// How an accepted pair shows its target ([`Reached`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shows {
    /// Every row of the target symbol.
    Symbol,
    /// The instances of the target symbol the parent's places hold.
    Held,
}

impl Evaluation<'_> {
    /// What the pairs of `decide` (the starting places of one parent thing)
    /// accept by `expr`, shown from the places `show` (a subset of
    /// `decide`, or all of it): the target symbols where a reference word
    /// shows them, the things of the held instances where `has` does.
    pub(super) fn pair_reached(
        &self,
        decide: &[&Inst],
        show: &[&Inst],
        child: usize,
        expr: &PairExpr,
        possible: bool,
        nested: bool,
    ) -> Reached {
        let mut summaries: HashMap<i64, PairSummary> = HashMap::new();
        let mut add = |symbol: i64, fact: PairSummary| {
            summaries
                .entry(symbol)
                .and_modify(|s| *s = s.add(fact))
                .or_insert(fact);
        };
        // A pair is judged on ALL its lines: `nested` (listing one level)
        // chooses what is shown, never what a pair is (adversarial case 29).
        for place in decide {
            let (refs, held) = self.lines_of(place, child, false);
            for (symbol, roles, relation) in refs {
                add(symbol, PairSummary::row(roles, relation));
            }
            for x in held {
                add(x.symbol, PairSummary::containment());
            }
        }
        let accepted: HashMap<i64, Shows> = summaries
            .into_iter()
            .filter_map(|(symbol, summary)| {
                let counts = |v: Kleene| v == Kleene::True || (possible && v == Kleene::Unknown);
                if !counts(expr.ast().eval(summary)) {
                    return None;
                }
                // What the conjunctions that hold of the pair show.
                let shows = expr
                    .normal_form()
                    .conjunctions()
                    .iter()
                    .filter(|conj| counts(conj.verdict(summary)))
                    .map(|conj| {
                        let pos = conj.positive();
                        let reference = |s: PairSummary| {
                            [EdgeAtom::Refs, EdgeAtom::Declares, EdgeAtom::Holds]
                                .iter()
                                .any(|a| s.has(*a))
                        };
                        if pos.contains(EdgeAtom::Has) {
                            Shows::Held
                        } else if !pos.is_empty() || reference(summary) {
                            Shows::Symbol
                        } else {
                            Shows::Held
                        }
                    })
                    .fold(Shows::Held, |a, b| {
                        if a == Shows::Symbol || b == Shows::Symbol {
                            Shows::Symbol
                        } else {
                            Shows::Held
                        }
                    });
                Some((symbol, shows))
            })
            .collect();
        let mut out = Reached::default();
        for place in show {
            let (refs, held) = self.lines_of(place, child, nested);
            for (symbol, _, _) in refs {
                if accepted.get(&symbol) == Some(&Shows::Symbol) {
                    out.referred.insert(symbol);
                }
            }
            for x in held {
                match accepted.get(&x.symbol) {
                    Some(Shows::Symbol) => {
                        out.referred.insert(x.symbol);
                    }
                    Some(Shows::Held) => {
                        out.held.insert(self.thing_in(child, x));
                    }
                    None => {}
                }
            }
        }
        out
    }

    /// The lines from one place, as point 3 reads them for statement
    /// `child`: the reference rows that belong to it (what each names and
    /// states), and the visible instances it holds.
    fn lines_of<'d>(
        &'d self,
        place: &Inst,
        child: usize,
        nested: bool,
    ) -> (Vec<(i64, i16, i16)>, Vec<&'d Inst>) {
        let data: &'d FixtureData = self.data;
        let refs = data
            .refs_in_object
            .get(&place.object)
            .map(|refs| {
                refs.iter()
                    .filter(|r| self.sees(child, r.layer))
                    .filter(|r| place.enter < r.enter && r.enter < place.exit)
                    .filter(|r| r.relation == 0 || r.level == place.level + 1)
                    .filter(|r| !nested || r.level == place.level + 1)
                    .map(|r| (r.to_symbol, r.roles, r.relation))
                    .collect()
            })
            .unwrap_or_default();
        let held = data
            .instances
            .iter()
            .filter(|x| self.sees(child, x.layer) && contains(place, x, nested))
            .collect();
        (refs, held)
    }
}
