//! THE SET STEPS RUN, OVER WHOLE OPERANDS (unit ST1b; `DECISIONS.md` "The
//! set steps", `7-ir.md` §3, `28-lens-d.md` §1 and §2).
//!
//! A statement whose head is a set expression that needs a value per
//! operand ([`crate::verb::SetExpression::needs_values`]: a `minus`, an
//! `intersect`, an operand filtered in its own parentheses) is given its
//! rows as a label use is: by ONE TEST ON THE INSTANCE ROW, the SOURCE TEST,
//! read in SQL with the statement's own words (the statement's filter
//! conjunction).  That is how a `union` of a label and a layer is given its
//! rows today ([`super::given`], unit X2: "in these layers OR a row its
//! labels hold"), so the three words are one mechanism: each operand is a
//! test on the row (a label's held rows, a layer's rows, `all`'s none), and
//! each step combines its operands' tests:
//!
//! ```text
//! A union B                 A OR B
//! A minus B                 A AND NOT (a row of one of B's symbols)
//! A minus instances(B)      A AND NOT B
//! A intersect B             (A AND a row of one of B's symbols) OR (B AND a row of one of A's)
//! A intersect instances(B)  A AND B
//! (A where T)               A AND T
//! ```
//!
//! The one thing a step needs that is not a test is AN OPERAND'S SYMBOLS
//! (`B`'s, for `minus` and `intersect` by symbol): a label holds them
//! ([`Held::symbols`]); any other value is read for them first, a read
//! kept to the probe cap in symbols as every statement's own read is
//! ([`index::db_diesel::Index::kept_symbols`]): "a read before every set
//! operand" (`7-ir.md` §4, rule 2).  The step itself is a set operation on
//! those symbol ids, in the engine, on whole values (`7-ir.md` §3); no row a
//! read returned is filtered here.
//!
//! PARTIAL VALUES (the sign law, [`crate::reference_answer`] point 10,
//! `28-lens-d.md` §2): a value is cut in symbols (a symbol may be missing)
//! or in rows only (every symbol there, not every instance: a label whose
//! statement did not read every instance).  At a value's sign (the `no`
//! words above it and the times it stands right of `minus`):
//!
//! - even: a cut value is a lower bound and is used as it is: the result is
//!   cut, and says so by the existing "at least" means;
//! - odd, which inside a statement is the right side of `minus` (by symbol:
//!   a value cut in symbols; under `instances( )`: cut in rows): absence
//!   from it is unknown, so each row of the left side IN HAND is ASKED of
//!   the cut value's own statement (unit ST2, [`Run::test_minus`],
//!   [`decide`], [`super::members`]): by its symbol (every row of the
//!   symbols in hand, a merged name asked once), or, under `instances( )`,
//!   the row itself.  Found: removed.  Not found: kept.  Not decided within
//!   the budget, or no restricted read exists (a cut layer): UNDECIDED, not
//!   kept, counted ([`SetValue::undecided`], [`TestCounts`]), and the result
//!   is cut, so the answer says it is incomplete.  Rows of the left side past
//!   the probe cap are not in hand: not kept, "at least".
//!
//! A cut operand of `intersect` is completed the same way ([`Run::completed`]):
//! its rows among the symbols the other side holds in hand are asked of its
//! statement, so beside a whole side the step is whole; two cut sides stay a
//! lower bound.  A cut left side of `minus` and a cut operand of `union` are
//! lower bounds, used as they are.
//!
//! A statement under an odd number of `no` uses the result's absences: the
//! same test decides its rows, and a result still inexact there is cut, and
//! `no` takes a cut source for unknown (unit NO5, `CoreNode::cut_source`):
//! one condition, no second mechanism.

use super::*;
use crate::verb::{Held, SetExpression, SetWord};
use index::db_diesel::{
    CompositeFilter, InstanceLayerMixin, LabelRowsMixin, NodePredicate, SymbolCap,
};
use std::sync::Arc;

/// Whether `statement` is given its rows by its set expression (unit ST1b):
/// its head is one that needs a value per operand.
pub(crate) fn is_set_statement(statement: &Statement) -> bool {
    statement
        .command()
        .set_expression()
        .is_some_and(|e| e.is_step() && e.needs_values())
}

/// What one step combined, for `askl explain`: the symbols of its two values
/// and of its result where they are known, and its state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepFact {
    pub left: Option<usize>,
    pub right: Option<usize>,
    pub out: Option<usize>,
    pub state: StepState,
    /// What the per-row test of a cut operand asked and found (unit ST2).
    pub tested: Option<TestCounts>,
}

/// WHAT A STEP'S PER-ROW TEST FOUND (unit ST2), in symbols: the symbols in
/// hand it asked about, those the cut value's statement would have found,
/// those it would not, and those it could not decide within the budget
/// (dropped, counted; `at_least`: rows past the probe cap were not in hand,
/// so more are undecided).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TestCounts {
    pub asked: usize,
    pub found: usize,
    pub not_found: usize,
    pub undecided: usize,
    pub at_least: bool,
}

impl TestCounts {
    fn add(self, other: TestCounts) -> TestCounts {
        TestCounts {
            asked: self.asked + other.asked,
            found: self.found + other.found,
            not_found: self.not_found + other.not_found,
            undecided: self.undecided + other.undecided,
            at_least: self.at_least || other.at_least,
        }
    }
}

/// The state of a step's result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    Whole,
    /// A lower bound.
    Cut,
    /// The step left this many symbols of its left side undecided (at
    /// least, when the count was itself cut), and kept none of them.
    Undecided {
        symbols: usize,
        at_least: bool,
    },
}

/// What a set statement is given (unit ST1b): its source test and whether
/// it is cut; each step, in the order the IR numbers them (post-order).
#[derive(Debug, Clone)]
pub struct SetValue {
    pub(crate) test: CompositeFilter,
    pub(crate) cut: bool,
    pub steps: Vec<StepFact>,
    /// How many symbols the test admits rows of, when it names them: the
    /// read of the statement's rows then makes no symbols step of its own
    /// ([`index::db_diesel::ReadBound::by_kept`]).
    pub pinned: Option<usize>,
}

impl SetValue {
    /// Rows the steps left undecided, in symbols, and whether that count is
    /// at least.
    pub fn undecided(&self) -> Option<(usize, bool)> {
        self.steps
            .iter()
            .filter_map(|s| match s.state {
                StepState::Undecided { symbols, at_least } => Some((symbols, at_least)),
                _ => None,
            })
            .reduce(|(a, x), (b, y)| (a + b, x || y))
    }
}

/// The value of a set expression while it is computed.
#[derive(Debug, Clone)]
struct Value {
    /// Its rows: a test on the instance row.
    test: CompositeFilter,
    /// Its symbols, when known.
    symbols: Option<Vec<SymbolId>>,
    /// A symbol may be missing.
    sym_cut: bool,
    /// A row may be missing (also when a symbol may be).
    row_cut: bool,
    /// It is `all` in braces: what the parent relates to, which has no
    /// symbols of its own to read.
    relative: bool,
    /// It is a `search(…)` or `loc(…)` operand, as written.
    content_scan: bool,
    /// Its test admits rows of at most this many symbols, named in it: the
    /// read of its rows needs no symbols step of its own (unit ST2: a second
    /// list of symbols in one predicate turned the planner from the symbols'
    /// key to a scan of the project's 5.3 million symbols, 4.8 s on dev).
    pins: Option<usize>,
}

impl Value {
    fn whole(test: CompositeFilter) -> Self {
        Value {
            test,
            symbols: None,
            sym_cut: false,
            row_cut: false,
            relative: false,
            content_scan: false,
            pins: None,
        }
    }

    fn whole_in_symbols(&self) -> bool {
        !self.sym_cut
    }
}

/// The test no row passes.
fn none() -> CompositeFilter {
    CompositeFilter::or(Vec::new())
}

/// A row of one of `symbols`.
fn of_symbols(symbols: &[SymbolId]) -> CompositeFilter {
    if symbols.is_empty() {
        none()
    } else {
        CompositeFilter::leaf(LabelRowsMixin::of_symbols(symbols))
    }
}

fn minus_symbols(a: &[SymbolId], b: &[SymbolId]) -> Vec<SymbolId> {
    let b: HashSet<SymbolId> = b.iter().copied().collect();
    a.iter().copied().filter(|s| !b.contains(s)).collect()
}

fn common_symbols(a: &[SymbolId], b: &[SymbolId]) -> Vec<SymbolId> {
    let b: HashSet<SymbolId> = b.iter().copied().collect();
    a.iter().copied().filter(|s| b.contains(s)).collect()
}

fn union_symbols(a: &[SymbolId], b: &[SymbolId]) -> Vec<SymbolId> {
    index::db_diesel::canonical_ids(a.iter().chain(b).copied())
}

/// Whether `statement` stands under an odd number of `no` (its own `no`
/// included): the sign its head's value stands at.
pub(crate) fn odd_under_no(statement: &Statement) -> bool {
    let mut odd = matches!(statement.kind(), ChildKind::No);
    let mut parent = statement.written_parent();
    while let Some(p) = parent {
        odd ^= matches!(p.kind(), ChildKind::No);
        parent = p.written_parent();
    }
    odd
}

/// THE SET STEPS THE ENGINE DOES NOT RUN YET, at the word, and what it says
/// (the residue of unit ST1a's refusal; the rest runs, unit ST1b):
///
/// - two materialised sources (`search(…)`, `loc(…)`, `layer { }`) in an
///   expression that compares: a statement's layers are made as one, and
///   their rows are not told apart by operand;
/// - a step that would read the symbols of `all` in braces (what the parent
///   relates to): on the right of `minus`, or by symbol beside `intersect`.
///
/// The agreement test compares every query the engine runs.
pub(crate) fn not_run_yet(statements: &[Rc<Statement>]) -> Option<(crate::span::Span, String)> {
    statements.iter().find_map(|s| {
        let expression = s.command().set_expression()?;
        if !(expression.is_step() && expression.needs_values()) {
            return None;
        }
        let materialised = s
            .command()
            .all_verbs()
            .filter(|v| v.is_source() && v.label_used().is_none() && v.name() != "all")
            .count();
        if expression.compares() && materialised > 1 {
            return Some((
                s.command().place().clone(),
                format!(
                    "`{}` compares two materialised sources, whose rows are not told apart yet: \
                     label one of them first (`quiet @s search(\"…\")`) and write `#s`",
                    expression.text()
                ),
            ));
        }
        symbols_of_all_needed(expression, false)
    })
}

/// The first step that would need the symbols of `all` in braces (`needed`:
/// the symbols of `expression`'s value are needed).
fn symbols_of_all_needed(
    expression: &SetExpression,
    needed: bool,
) -> Option<(crate::span::Span, String)> {
    match expression {
        SetExpression::Operand { .. } => None,
        SetExpression::Filtered { inner, .. } => symbols_of_all_needed(inner, needed),
        SetExpression::Step {
            word,
            at,
            left,
            right,
            instances,
        } => {
            let (left_needed, right_needed) = match (word, instances) {
                (SetWord::Union, _) => (needed, needed),
                (SetWord::Minus, false) => (needed, true),
                (SetWord::Minus, true) | (SetWord::Intersect, true) => (needed, needed),
                (SetWord::Intersect, false) => (true, true),
            };
            for (side, side_needed) in [(left, left_needed), (right, right_needed)] {
                if side_needed && holds_all_in_braces(side) {
                    return Some((
                        at.clone(),
                        format!(
                            "`{}` compares the symbols of `{}`, what the parent relates to, which \
                             are not read by themselves yet: write `all` only as the left side of \
                             `minus` here",
                            word.word(),
                            side.text()
                        ),
                    ));
                }
                if let Some(found) = symbols_of_all_needed(side, side_needed) {
                    return Some(found);
                }
            }
            None
        }
    }
}

fn holds_all_in_braces(expression: &SetExpression) -> bool {
    match expression {
        SetExpression::Operand { all_in_braces, .. } => *all_in_braces,
        SetExpression::Filtered { inner, .. } => holds_all_in_braces(inner),
        SetExpression::Step { left, right, .. } => {
            holds_all_in_braces(left) || holds_all_in_braces(right)
        }
    }
}

/// THE VALUES OF THE SET STATEMENTS OF ONE TREE, computed right after its
/// layers are made (phase M) and before its probes: their operands are its
/// earlier trees' labels (answered whole) and its own layers.  Kept in
/// [`super::compiled::CompiledFacts::set_values`]; the sentences the steps
/// say are the statement's warnings.
pub(super) async fn compute_tree(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    tree: &[Rc<Statement>],
) -> Result<(), pest::error::Error<Rule>> {
    for statement in tree.iter().filter(|s| is_set_statement(s)) {
        let mut run = Run {
            ctx,
            cfg,
            statement,
            steps: Vec::new(),
            notes: Vec::new(),
            top: None,
            at_top: true,
        };
        let value = run.statement_value().await?;
        let Run { steps, notes, .. } = run;
        statement.get_state_mut().warnings.extend(notes);
        ctx.compiled
            .set_values
            .insert(statement_key(statement), value_of(value, steps));
    }
    Ok(())
}

fn value_of(
    (test, cut, pinned): (CompositeFilter, bool, Option<usize>),
    steps: Vec<StepFact>,
) -> SetValue {
    SetValue {
        test,
        cut,
        steps,
        pinned,
    }
}

/// One statement's computation.
struct Run<'a> {
    ctx: &'a ExecutionContext,
    cfg: &'a ControlFlowGraph,
    statement: &'a Rc<Statement>,
    steps: Vec<StepFact>,
    notes: Vec<Diagnostic>,
    /// The two sides of the expression's top step, once computed.
    top: Option<(Value, Value)>,
    /// No step has been entered yet.
    at_top: bool,
}

impl Run<'_> {
    fn failed(&self, what: &str, e: anyhow::Error) -> pest::error::Error<Rule> {
        self.statement
            .command()
            .failed(format!("Failed to read {what}: {e}"))
    }

    fn issuer(&self) -> Issuer {
        Issuer {
            statement: Some(statement_key(self.statement)),
            step: Step::Given,
        }
    }

    /// The source test of the statement and whether it is cut.
    async fn statement_value(
        &mut self,
    ) -> Result<(CompositeFilter, bool, Option<usize>), pest::error::Error<Rule>> {
        let expression = self
            .statement
            .command()
            .set_expression()
            .expect("a set statement has a set expression")
            .clone();
        let odd = odd_under_no(self.statement);
        let mut value = self.eval(&expression, odd).await?;
        if let Some((l, r)) = self.top.take() {
            self.sentences(&expression, l, r).await?;
        }
        // `symbol` widens the result to every row of its symbols.  A value
        // relative to the parent (`all` in braces) has no symbols before the
        // statement's own read, which finds its rows among what the parent
        // relates to: that read applies `symbol` as it does to any statement
        // in braces (`optional::child_keeps`), from the rows in hand.
        if self.statement.stands_for_symbols() && !value.relative {
            self.symbols(&mut value).await?;
            let symbols = value.symbols.clone().unwrap_or_default();
            return Ok((of_symbols(&symbols), value.sym_cut, Some(symbols.len())));
        }
        let pinned = value.pins.filter(|_| !value.relative);
        Ok((value.test, value.row_cut, pinned))
    }

    /// The symbols of `value`, read when not known: the symbols of the rows
    /// its test admits, kept to the probe cap (cut past it).
    async fn symbols(&self, value: &mut Value) -> Result<(), pest::error::Error<Rule>> {
        if value.symbols.is_some() {
            return Ok(());
        }
        debug_assert!(!value.relative, "refused by `not_run_yet`");
        let predicate = NodePredicate::new(value.test.clone());
        let kept = issued_for(
            self.issuer(),
            self.cfg.index.kept_symbols(
                &predicate,
                SymbolCap::of_probe(self.ctx.probe_cap),
                &self.ctx.eph,
            ),
        )
        .await
        .map_err(|e| self.failed("an operand's symbols", e))?;
        // The symbols of rows that may be missing may be missing too.
        value.sym_cut |= kept.cut || value.row_cut;
        value.row_cut |= value.sym_cut;
        // Past the probe cap the test admits symbols the read did not keep.
        value.pins = value.pins.or((!kept.cut).then_some(kept.ids.len()));
        value.symbols = Some(kept.ids);
        Ok(())
    }

    /// The source written at `at`.
    fn operand(&self, at: usize) -> Arc<dyn crate::verb::Verb> {
        self.statement
            .command()
            .all_verbs()
            .find(|v| v.is_source() && v.span().start() == at)
            .cloned()
            .expect("an operand is a source of its statement")
    }

    /// The value of one operand.
    fn leaf(&self, at: usize, all_in_braces: bool) -> Value {
        let verb = self.operand(at);
        if let Some(label) = verb.label_used() {
            let mut held = Held::default();
            for provider in super::given::providers(self.statement) {
                if provider.command().get_labels().iter().any(|l| l == label) {
                    if let Some(rows) = provider.get_selection(self.ctx) {
                        held.add(&provider, &rows);
                    }
                }
            }
            return Value {
                test: held.test(false),
                symbols: Some(held.symbols()),
                sym_cut: held.cut(true),
                row_cut: held.cut(false),
                relative: false,
                content_scan: false,
                pins: Some(held.symbols().len()),
            };
        }
        if verb.name() == "all" {
            let mut value = Value::whole(CompositeFilter::and(Vec::new()));
            value.relative = all_in_braces;
            return value;
        }
        // A materialised source: the rows of the layers the statement made
        // (one per expression that compares: `not_run_yet`).
        let key = statement_key(self.statement);
        let layers = self
            .ctx
            .compiled
            .layers_made
            .get(&key)
            .cloned()
            .unwrap_or_default();
        let mut value = Value::whole(if layers.is_empty() {
            none()
        } else {
            CompositeFilter::leaf(InstanceLayerMixin::new(&layers))
        });
        let cut = self.ctx.compiled.layers_cut.contains(&key);
        value.sym_cut = cut;
        value.row_cut = cut;
        value.content_scan = matches!(verb.name(), "search" | "loc");
        value
    }

    /// The value of `expression` at the sign `odd` (`28-lens-d.md` §2).
    fn eval<'e>(
        &'e mut self,
        expression: &'e SetExpression,
        odd: bool,
    ) -> Pin<Box<dyn Future<Output = Result<Value, pest::error::Error<Rule>>> + 'e>> {
        Box::pin(async move {
            match expression {
                SetExpression::Operand {
                    at, all_in_braces, ..
                } => Ok(self.leaf(*at, *all_in_braces)),
                SetExpression::Filtered { inner, filter, .. } => {
                    let inner = self.eval(inner, odd).await?;
                    let mut parts = vec![inner.test];
                    parts.extend(filter.iter().cloned());
                    Ok(Value {
                        test: CompositeFilter::and(parts),
                        symbols: None,
                        // Its symbols are those of the rows that pass.
                        sym_cut: inner.row_cut,
                        row_cut: inner.row_cut,
                        relative: inner.relative,
                        content_scan: false,
                        pins: inner.pins,
                    })
                }
                SetExpression::Step {
                    word,
                    left,
                    right,
                    instances,
                    ..
                } => {
                    let right_odd = match word {
                        SetWord::Minus => !odd,
                        SetWord::Union | SetWord::Intersect => odd,
                    };
                    let top = std::mem::replace(&mut self.at_top, false);
                    let mut l = self.eval(left, odd).await?;
                    let mut r = self.eval(right, right_odd).await?;
                    let by_symbol = !instances && *word != SetWord::Union;
                    if by_symbol {
                        if *word == SetWord::Intersect {
                            self.symbols(&mut l).await?;
                        }
                        self.symbols(&mut r).await?;
                    }
                    let (left_n, right_n) = (count(&l), count(&r));
                    if top {
                        self.top = Some((l.clone(), r.clone()));
                    }
                    let (value, undecided, tested) = self
                        .step(*word, *instances, l, r, odd, (left, right))
                        .await?;
                    let state = match undecided {
                        Some((symbols, at_least)) => StepState::Undecided { symbols, at_least },
                        None if value.row_cut => StepState::Cut,
                        None => StepState::Whole,
                    };
                    self.steps.push(StepFact {
                        left: left_n,
                        right: right_n,
                        out: count(&value),
                        state,
                        tested,
                    });
                    Ok(value)
                }
            }
        })
    }

    /// One step over two values.  `odd`: the step's own sign; its right
    /// side stands at the other one under `minus`.  The second part of the
    /// result: the symbols of the left side it left undecided; the third,
    /// what its per-row test of a cut operand found (unit ST2).
    /// `expressions`: the two sides as written, for that test.
    async fn step(
        &self,
        word: SetWord,
        by_rows: bool,
        l: Value,
        r: Value,
        odd: bool,
        expressions: (&SetExpression, &SetExpression),
    ) -> Result<StepOutcome, pest::error::Error<Rule>> {
        let relative = l.relative || r.relative;
        Ok(match (word, by_rows) {
            (SetWord::Union, _) => (
                Value {
                    test: CompositeFilter::or(vec![l.test, r.test]),
                    symbols: match (&l.symbols, &r.symbols) {
                        (Some(a), Some(b)) => Some(union_symbols(a, b)),
                        _ => None,
                    },
                    sym_cut: l.sym_cut || r.sym_cut,
                    row_cut: l.row_cut || r.row_cut,
                    relative,
                    content_scan: false,
                    pins: l.pins.zip(r.pins).map(|(a, b)| a + b),
                },
                None,
                None,
            ),
            (SetWord::Minus, _) => {
                let removed = if by_rows {
                    r.test.clone()
                } else {
                    of_symbols(r.symbols.as_deref().unwrap_or_default())
                };
                let known = if by_rows {
                    !r.row_cut
                } else {
                    r.whole_in_symbols()
                };
                let kept =
                    CompositeFilter::and(vec![l.test.clone(), CompositeFilter::not(removed)]);
                if !known {
                    // THE PER-ROW TEST (unit ST2): each row of the left side
                    // in hand is asked of the right side's statement.
                    if let Some(tested) = self.test_minus(&l, &kept, by_rows, expressions.1).await?
                    {
                        return Ok(tested);
                    }
                }
                if !known && !odd {
                    // THE SIGN LAW: absence from a cut right side is unknown.
                    // A row whose key is among its rows is removed as known;
                    // every other row is undecided, not kept, and counted.
                    let undecided = issued_for(
                        self.issuer(),
                        self.cfg.index.kept_symbols(
                            &NodePredicate::new(kept),
                            SymbolCap::of_probe(self.ctx.probe_cap),
                            &self.ctx.eph,
                        ),
                    )
                    .await
                    .map_err(|e| self.failed("what a step left undecided", e))?;
                    let mut value = Value::whole(none());
                    value.symbols = Some(Vec::new());
                    value.pins = Some(0);
                    value.sym_cut = true;
                    value.row_cut = true;
                    (value, Some((undecided.ids.len(), undecided.cut)), None)
                } else {
                    // At an odd sign a cut right side is a lower bound, so
                    // the result holds more than the truth: inexact, cut.
                    let inexact = !known;
                    (
                        Value {
                            test: kept,
                            symbols: match (&l.symbols, by_rows) {
                                (Some(a), false) => {
                                    Some(minus_symbols(a, r.symbols.as_deref().unwrap_or_default()))
                                }
                                _ => None,
                            },
                            sym_cut: l.sym_cut || inexact,
                            row_cut: l.row_cut || inexact,
                            relative,
                            content_scan: false,
                            pins: l.pins,
                        },
                        None,
                        None,
                    )
                }
            }
            (SetWord::Intersect, true) => {
                // A cut side's rows among the other's symbols in hand are
                // asked of its statement (unit ST2).
                let (lt, lc, lcount) = self.completed(&l, &r, expressions.0).await?;
                let (rt, rc, rcount) = self.completed(&r, &l, expressions.1).await?;
                let cut = lc || rc;
                (
                    Value {
                        test: CompositeFilter::and(vec![lt, rt]),
                        symbols: None,
                        sym_cut: cut,
                        row_cut: cut,
                        relative,
                        content_scan: false,
                        pins: l.pins.or(r.pins),
                    },
                    None,
                    tested_sum(lcount.map(|c| c.0), rcount.map(|c| c.0)),
                )
            }
            (SetWord::Intersect, false) => {
                let (lt, lc, lcount) = self.completed(&l, &r, expressions.0).await?;
                let (rt, rc, rcount) = self.completed(&r, &l, expressions.1).await?;
                let (ls, rs) = (
                    l.symbols.clone().unwrap_or_default(),
                    r.symbols.clone().unwrap_or_default(),
                );
                // The symbols each side holds, with what its test found.
                let ls = union_symbols(
                    &ls,
                    &lcount.as_ref().map(|c| c.1.clone()).unwrap_or_default(),
                );
                let rs = union_symbols(
                    &rs,
                    &rcount.as_ref().map(|c| c.1.clone()).unwrap_or_default(),
                );
                let sym_cut = lc || rc;
                (
                    Value {
                        test: CompositeFilter::or(vec![
                            CompositeFilter::and(vec![lt, of_symbols(&rs)]),
                            CompositeFilter::and(vec![rt, of_symbols(&ls)]),
                        ]),
                        symbols: Some(common_symbols(&ls, &rs)),
                        sym_cut,
                        row_cut: sym_cut,
                        relative,
                        content_scan: false,
                        pins: Some(union_symbols(&ls, &rs).len()),
                    },
                    None,
                    tested_sum(lcount.map(|c| c.0), rcount.map(|c| c.0)),
                )
            }
        })
    }

    /// THE PER-ROW TEST OF A CUT RIGHT SIDE OF `minus` (unit ST2): the rows
    /// of the left side in hand that are not removed as known (`kept`),
    /// their symbols read to the probe cap, each asked of the right side's
    /// statement ([`decide`]) by symbol (every row of the symbols in hand:
    /// a merged name is one symbol, asked once), or by the row itself under
    /// `instances( )`.  Found: removed.  Not found: kept.  Undecided (the
    /// test stopped at a budget): not kept, counted.  Rows past the probe
    /// cap are not in hand: not kept, and the result says "at least".
    /// `None`: the right side has no restricted read; the caller leaves the
    /// rows undecided as before.
    async fn test_minus(
        &self,
        l: &Value,
        kept: &CompositeFilter,
        by_rows: bool,
        right: &SetExpression,
    ) -> Result<Option<StepOutcome>, pest::error::Error<Rule>> {
        // `all` in braces is what the parent relates to: its rows are not in
        // hand here (the read of the statement from its parent holds them).
        if l.relative {
            return Ok(None);
        }
        let in_hand = issued_for(
            self.issuer(),
            self.cfg.index.kept_symbols(
                &NodePredicate::new(kept.clone()),
                SymbolCap::of_probe(self.ctx.probe_cap),
                &self.ctx.eph,
            ),
        )
        .await
        .map_err(|e| self.failed("the rows a step tests", e))?;
        // Past the probe cap the result is a lower bound: the symbols in hand
        // are kept to the read cap, so that what the result names is never
        // more than its read keeps.
        let mut in_hand = in_hand;
        if in_hand.cut {
            in_hand.ids.truncate(self.ctx.eph.read_cap().max(1));
        }
        let asked = of_symbols(&in_hand.ids);
        let Some(mut decided) = issued_for(
            self.issuer(),
            decide(self.ctx, self.cfg, self.statement, right, &asked, 0),
        )
        .await
        .map_err(|e| self.failed("the test of a cut value", e))?
        else {
            return Ok(None);
        };
        let found = if by_rows {
            // A symbol is found when one of its rows in hand is.
            issued_for(
                self.issuer(),
                symbols_of(
                    self.ctx,
                    self.cfg,
                    &CompositeFilter::and(vec![kept.clone(), decided.test.clone()]),
                ),
            )
            .await
        } else {
            issued_for(self.issuer(), decided.symbols(self.ctx, self.cfg)).await
        }
        .map_err(|e| self.failed("what the test of a cut value found", e))?;
        let Some(found) = found else {
            return Ok(None);
        };
        let found = common_symbols(&in_hand.ids, &found);
        let not_found = minus_symbols(&in_hand.ids, &found);
        let undecided = if decided.cut { not_found.len() } else { 0 };
        let counts = TestCounts {
            asked: in_hand.ids.len(),
            found: found.len(),
            not_found: if decided.cut { 0 } else { not_found.len() },
            undecided,
            at_least: in_hand.cut,
        };
        let cut = in_hand.cut || decided.cut || l.row_cut;
        let value = if decided.cut {
            // Absence from a lower bound is unknown: none kept.
            let mut value = Value::whole(none());
            value.symbols = Some(Vec::new());
            value.pins = Some(0);
            value
        } else if by_rows {
            Value {
                test: CompositeFilter::and(vec![
                    kept.clone(),
                    asked.clone(),
                    CompositeFilter::not(decided.test),
                ]),
                symbols: None,
                pins: Some(in_hand.ids.len()),
                ..Value::whole(none())
            }
        } else {
            Value {
                test: CompositeFilter::and(vec![l.test.clone(), of_symbols(&not_found)]),
                pins: Some(not_found.len()),
                symbols: Some(not_found),
                ..Value::whole(none())
            }
        };
        let value = Value {
            sym_cut: cut,
            row_cut: cut,
            relative: l.relative,
            ..value
        };
        let undecided = (decided.cut || in_hand.cut).then_some((undecided, in_hand.cut));
        Ok(Some((value, undecided, Some(counts))))
    }

    /// THE ROWS OF `side` COMPLETED FOR `intersect` (unit ST2): a cut side
    /// (cut in symbols or in rows) has its rows among the symbols `other`
    /// holds in hand asked of its statement ([`decide`]); what it holds and
    /// what its test found, as a test on the row.  `intersect` keeps of each
    /// side only the rows whose symbol the other holds, so with the other
    /// side whole in symbols that is all of them.  Still a lower bound: the
    /// other side's symbols in hand are not all of them, or the test
    /// stopped at a budget, or no restricted read exists.  With the counts
    /// and the symbols found.
    async fn completed(
        &self,
        side: &Value,
        other: &Value,
        expression: &SetExpression,
    ) -> Result<Completed, pest::error::Error<Rule>> {
        if !side.row_cut {
            return Ok((side.test.clone(), false, None));
        }
        let symbols = match &other.symbols {
            Some(symbols) => Some(symbols.clone()),
            None => issued_for(self.issuer(), symbols_of(self.ctx, self.cfg, &other.test))
                .await
                .map_err(|e| self.failed("the symbols a step tests", e))?,
        };
        let Some(symbols) = symbols else {
            return Ok((side.test.clone(), true, None));
        };
        let asked = of_symbols(&symbols);
        let decided = issued_for(
            self.issuer(),
            decide(self.ctx, self.cfg, self.statement, expression, &asked, 0),
        )
        .await
        .map_err(|e| self.failed("the test of a cut value", e))?;
        let Some(mut decided) = decided else {
            return Ok((side.test.clone(), true, None));
        };
        let found = issued_for(self.issuer(), decided.symbols(self.ctx, self.cfg))
            .await
            .map_err(|e| self.failed("what the test of a cut value found", e))?;
        let Some(found) = found else {
            return Ok((side.test.clone(), true, None));
        };
        let found = common_symbols(&symbols, &found);
        let rest = symbols.len() - found.len();
        let counts = TestCounts {
            asked: symbols.len(),
            found: found.len(),
            not_found: if decided.cut { 0 } else { rest },
            undecided: if decided.cut { rest } else { 0 },
            at_least: other.sym_cut,
        };
        let cut = other.sym_cut || decided.cut;
        Ok((
            CompositeFilter::or(vec![side.test.clone(), decided.test]),
            cut,
            Some((counts, found)),
        ))
    }
}

/// What [`Run::step`] gives: the result, the undecided symbols of its left
/// side (and whether that is at least), what its per-row test found.
type StepOutcome = (Value, Option<(usize, bool)>, Option<TestCounts>);

/// What [`Run::completed`] gives: the side's rows as a test, whether that
/// is a lower bound, and what its test asked and found.
type Completed = (CompositeFilter, bool, Option<(TestCounts, Vec<SymbolId>)>);

fn tested_sum(a: Option<TestCounts>, b: Option<TestCounts>) -> Option<TestCounts> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.add(b)),
        (a, b) => a.or(b),
    }
}

impl Run<'_> {
    /// THE TWO SENTENCES ABOUT AN ANSWER (`DECISIONS.md` "The set steps",
    /// the owner's texts), said of the expression's top step, only when both
    /// its sides are whole:
    ///
    /// - sides that can never share a symbol (both not empty, no symbol in
    ///   common, and no project in common; or one is a `search` / `loc`
    ///   match, a symbol of its own): `intersect` keeps none, `minus`
    ///   removed nothing;
    /// - an empty `minus` by symbol (every symbol of the left side is on
    ///   the right) whose exact form `instances( … )` the engine checked to
    ///   leave rows: the offer of the exact form.
    async fn sentences(
        &mut self,
        expression: &SetExpression,
        mut l: Value,
        mut r: Value,
    ) -> Result<(), pest::error::Error<Rule>> {
        let SetExpression::Step {
            word,
            at,
            left,
            right,
            instances,
        } = expression
        else {
            return Ok(());
        };
        let whole = |v: &Value| !v.sym_cut && !v.row_cut && !v.relative;
        if *word == SetWord::Union || !whole(&l) || !whole(&r) {
            return Ok(());
        }
        self.symbols(&mut l).await?;
        self.symbols(&mut r).await?;
        if !whole(&l) || !whole(&r) {
            return Ok(());
        }
        let (ls, rs) = (l.symbols.clone().unwrap(), r.symbols.clone().unwrap());
        if ls.is_empty() || rs.is_empty() {
            return Ok(());
        }
        let (x, y) = (left.text(), right.text());
        let y_written = if *instances {
            format!("instances({})", crate::verb::unparenthesised(&y))
        } else {
            y.clone()
        };
        let result = match word {
            SetWord::Intersect => "`intersect` keeps none",
            _ => "`minus` removed nothing",
        };
        if common_symbols(&ls, &rs).is_empty() {
            let (lp, rp) = (self.projects(&ls).await?, self.projects(&rs).await?);
            if !lp.iter().any(|p| rp.contains(p)) {
                let names = self.project_names().await?;
                let listed = lp
                    .iter()
                    .chain(&rp)
                    .map(|p| match names.get(p) {
                        Some(name) => format!("`{name}`"),
                        None => format!("project {p}"),
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                self.notes.push(Diagnostic::note(
                    at.clone(),
                    format!(
                        "`{x}` and `{y_written}` come from different projects ({listed}) and \
                         share no symbol, so {result}"
                    ),
                ));
            } else if l.content_scan || r.content_scan {
                let (scan, other) = if l.content_scan {
                    (&x, &y_written)
                } else {
                    (&y_written, &x)
                };
                self.notes.push(Diagnostic::note(
                    at.clone(),
                    format!(
                        "`{scan}` holds its matches as a symbol of their own, so it shares no \
                         symbol with `{other}`, and {result}"
                    ),
                ));
            }
            return Ok(());
        }
        let removes_every_symbol =
            *word == SetWord::Minus && !instances && minus_symbols(&ls, &rs).is_empty();
        if removes_every_symbol {
            // Whether the exact form leaves a row of the statement: its words
            // AND the left side AND not a row of the right side.
            let mut parts = self.statement.predicate().filter_parts().to_vec();
            parts.push(l.test.clone());
            parts.push(CompositeFilter::not(r.test.clone()));
            let leaves_rows = issued_for(
                self.issuer(),
                self.cfg
                    .index
                    .has_symbol_matching(&NodePredicate::and(parts), &self.ctx.eph),
            )
            .await
            .map_err(|e| self.failed("what `instances( )` would leave", e))?;
            if leaves_rows {
                self.notes.push(Diagnostic::note(
                    at.clone(),
                    format!(
                        "every symbol in `{x}` is also in `{y}`, so `minus` keeps none. `{y}` \
                         holds other instances of them: write `{x} minus instances({})` to \
                         remove only the same instances.",
                        crate::verb::unparenthesised(&y)
                    ),
                ));
            }
        }
        Ok(())
    }

    /// The projects of `symbols`, each once, in the order first met.
    async fn projects(&self, symbols: &[SymbolId]) -> Result<Vec<i32>, pest::error::Error<Rule>> {
        let rows = issued_for(
            self.issuer(),
            self.cfg
                .index
                .instances_matching(&NodePredicate::new(of_symbols(symbols)), &self.ctx.eph),
        )
        .await
        .map_err(|e| self.failed("the projects of an operand", e))?;
        let mut out: Vec<i32> = Vec::new();
        for row in rows {
            if !out.contains(&row.project) {
                out.push(row.project);
            }
        }
        out.sort_unstable();
        Ok(out)
    }

    async fn project_names(&self) -> Result<HashMap<i32, String>, pest::error::Error<Rule>> {
        let states = self
            .cfg
            .index
            .what_projects_state()
            .await
            .map_err(|e| self.failed("the projects' names", e))?;
        Ok(states.into_iter().map(|s| (s.project, s.name)).collect())
    }
}

/// How many symbols a value holds, when known.
fn count(value: &Value) -> Option<usize> {
    value.symbols.as_ref().map(Vec::len)
}

// ------------------------------------------------- the per-row test (ST2)

/// A VALUE DECIDED OVER THE ROWS ASKED (unit ST2, [`super::members`]): its
/// rows among them, as a test on the instance row (within the rows asked),
/// their symbols when read, and whether it is a lower bound there (a test
/// stopped at its budget, or a source no restricted read can ask).
#[derive(Debug, Clone)]
pub(crate) struct Decided {
    pub(crate) test: CompositeFilter,
    pub(crate) symbols: Option<Vec<SymbolId>>,
    pub(crate) cut: bool,
}

/// The symbols of the rows `test` admits, read to the probe cap: `None`
/// past it (more than the rows asked about can hold, so a value decided
/// over them is not read whole).
async fn symbols_of(
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
    test: &CompositeFilter,
) -> anyhow::Result<Option<Vec<SymbolId>>> {
    let kept = cfg
        .index
        .kept_symbols(
            &NodePredicate::new(test.clone()),
            SymbolCap::of_probe(ctx.probe_cap),
            &ctx.eph,
        )
        .await?;
    Ok((!kept.cut).then_some(kept.ids))
}

impl Decided {
    async fn symbols(
        &mut self,
        ctx: &ExecutionContext,
        cfg: &ControlFlowGraph,
    ) -> anyhow::Result<Option<Vec<SymbolId>>> {
        if self.symbols.is_none() {
            self.symbols = symbols_of(ctx, cfg, &self.test).await?;
        }
        Ok(self.symbols.clone())
    }
}

/// THE VALUE OF SET STATEMENT `statement` OVER THE ROWS `asked` (unit
/// ST2): its expression decided over them ([`decide`]), widened by
/// `symbol` to every row of its symbols there.  `None`: an operand no
/// restricted read can ask.
pub(crate) fn decide_statement<'a>(
    ctx: &'a ExecutionContext,
    cfg: &'a ControlFlowGraph,
    statement: &'a Rc<Statement>,
    asked: &'a CompositeFilter,
    depth: usize,
) -> super::members::Asked<'a, (CompositeFilter, bool)> {
    Box::pin(async move {
        let Some(expression) = statement.command().set_expression().cloned() else {
            return Ok(None);
        };
        let Some(mut value) = decide(ctx, cfg, statement, &expression, asked, depth).await? else {
            return Ok(None);
        };
        if statement.stands_for_symbols() {
            let Some(symbols) = value.symbols(ctx, cfg).await? else {
                return Ok(None);
            };
            return Ok(Some((
                CompositeFilter::and(vec![of_symbols(&symbols), asked.clone()]),
                value.cut,
            )));
        }
        Ok(Some((value.test, value.cut)))
    })
}

/// THE VALUE OF `expression` (of `statement`) AMONG THE ROWS `asked` (every
/// row of some symbols: a value decided by symbol over them is decided for
/// those symbols), each operand asked as a label is ([`super::members`]),
/// each step combined as [`Run::step`] combines whole values.  A lower bound
/// (`cut`) where an operand's test stopped at its budget; at the odd sign of
/// a right side of `minus` that is unknown, so the step keeps none.
pub(crate) fn decide<'a>(
    ctx: &'a ExecutionContext,
    cfg: &'a ControlFlowGraph,
    statement: &'a Rc<Statement>,
    expression: &'a SetExpression,
    asked: &'a CompositeFilter,
    depth: usize,
) -> super::members::Asked<'a, Decided> {
    Box::pin(async move {
        let within = |test: CompositeFilter| CompositeFilter::and(vec![test, asked.clone()]);
        match expression {
            SetExpression::Operand {
                at, all_in_braces, ..
            } => {
                let verb = statement
                    .command()
                    .all_verbs()
                    .find(|v| v.is_source() && v.span().start() == *at)
                    .cloned()
                    .expect("an operand is a source of its statement");
                if let Some(label) = verb.label_used() {
                    let mut tests = Vec::new();
                    let mut cut = false;
                    for provider in super::given::providers(statement) {
                        if !provider.command().get_labels().iter().any(|l| l == label) {
                            continue;
                        }
                        let Some((test, c)) =
                            super::members::label_rows(ctx, cfg, &provider, asked, false, depth)
                                .await?
                        else {
                            return Ok(None);
                        };
                        tests.push(test);
                        cut |= c;
                    }
                    return Ok(Some(Decided {
                        test: within(CompositeFilter::or(tests)),
                        symbols: None,
                        cut,
                    }));
                }
                if verb.name() == "all" {
                    // What the parent relates to has no rows of its own.
                    return Ok((!*all_in_braces).then(|| Decided {
                        test: asked.clone(),
                        symbols: None,
                        cut: false,
                    }));
                }
                let key = statement_key(statement);
                if ctx.compiled.layers_cut.contains(&key) {
                    return Ok(None);
                }
                let layers = ctx
                    .compiled
                    .layers_made
                    .get(&key)
                    .cloned()
                    .unwrap_or_default();
                Ok(Some(Decided {
                    test: if layers.is_empty() {
                        none()
                    } else {
                        within(CompositeFilter::leaf(InstanceLayerMixin::new(&layers)))
                    },
                    symbols: None,
                    cut: false,
                }))
            }
            SetExpression::Filtered { inner, filter, .. } => {
                let Some(inner) = decide(ctx, cfg, statement, inner, asked, depth).await? else {
                    return Ok(None);
                };
                let mut parts = vec![inner.test];
                parts.extend(filter.iter().cloned());
                Ok(Some(Decided {
                    test: CompositeFilter::and(parts),
                    symbols: None,
                    cut: inner.cut,
                }))
            }
            SetExpression::Step {
                word,
                left,
                right,
                instances,
                ..
            } => {
                let Some(mut l) = decide(ctx, cfg, statement, left, asked, depth).await? else {
                    return Ok(None);
                };
                let Some(mut r) = decide(ctx, cfg, statement, right, asked, depth).await? else {
                    return Ok(None);
                };
                let by_symbol = !instances && *word != SetWord::Union;
                Ok(Some(match (word, by_symbol) {
                    (SetWord::Union, _) => Decided {
                        test: CompositeFilter::or(vec![l.test, r.test]),
                        symbols: None,
                        cut: l.cut || r.cut,
                    },
                    // Absence from a lower bound is unknown: none kept.
                    (SetWord::Minus, _) if r.cut => Decided {
                        test: none(),
                        symbols: Some(Vec::new()),
                        cut: true,
                    },
                    (SetWord::Minus, false) => Decided {
                        test: CompositeFilter::and(vec![l.test, CompositeFilter::not(r.test)]),
                        symbols: None,
                        cut: l.cut,
                    },
                    (SetWord::Minus, true) => {
                        let Some(removed) = r.symbols(ctx, cfg).await? else {
                            return Ok(None);
                        };
                        Decided {
                            test: CompositeFilter::and(vec![
                                l.test,
                                CompositeFilter::not(of_symbols(&removed)),
                            ]),
                            symbols: None,
                            cut: l.cut,
                        }
                    }
                    (SetWord::Intersect, false) => Decided {
                        test: CompositeFilter::and(vec![l.test, r.test]),
                        symbols: None,
                        cut: l.cut || r.cut,
                    },
                    (SetWord::Intersect, true) => {
                        let (Some(ls), Some(rs)) =
                            (l.symbols(ctx, cfg).await?, r.symbols(ctx, cfg).await?)
                        else {
                            return Ok(None);
                        };
                        Decided {
                            test: CompositeFilter::or(vec![
                                CompositeFilter::and(vec![l.test, of_symbols(&rs)]),
                                CompositeFilter::and(vec![r.test, of_symbols(&ls)]),
                            ]),
                            symbols: Some(common_symbols(&ls, &rs)),
                            cut: l.cut || r.cut,
                        }
                    }
                }))
            }
        }
    })
}
