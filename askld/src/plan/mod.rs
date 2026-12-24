//! THE PLAN, UNFUSED, AND WHERE SQL ENDS (unit A3; decisions 10 to 12,
//! `7-ir.md` §3, §4 and §10).
//!
//! A query compiles to a small typed plan, which is printed and tested, and
//! nothing rewrites it (decision 10).  This module holds the plan in two
//! steps:
//!
//! 1. **The IR, unfused** ([`Ir`]): one instruction per statement
//!    ([`StatementOp`]), per condition -- a line of a core between a
//!    statement and the statement it is in ([`ConditionOp`]) -- and per set
//!    operand -- a source of a statement ([`OperandOp`]).  Each instruction
//!    is a numbered value (`%n`) with a row type ([`RowType`]: Symbol,
//!    Instance, Object, Reference) and no mode: a mode (`whole`, `cut`)
//!    says what a read returned, and nothing of the IR has been read.  Each
//!    is, as built, a read of its own.  Built from the
//!    parse alone, with no database, by [`build::of_query`], which also
//!    builds the dependency graph, applies the top-level refusal and marks
//!    the roles, and which the execution starts from; from the statement
//!    records by [`build::of_statements_under`]; the statements are
//!    numbered as `askl explain` numbers them, so the statement values the
//!    explanation prints in its IR part ARE the statement instructions of
//!    this IR, and the conditions and operands are numbered after them.
//! 2. **Where SQL ends** ([`place::place_reads`]): a PURE function of the
//!    IR, the bounded counts the probes and the count reads found
//!    ([`Counts`]) and the budgets ([`Budgets`]), returning the placed plan
//!    ([`place::Placed`]): which instructions are read by themselves and
//!    combined in the engine, which are fused into their consumer as a
//!    test, where each fence stands, which statement is each core's root,
//!    and, where no placement keeps a read within the budgets, the stop
//!    ([`place::Stop`]).
//!
//! THE STOP SENTENCE (`7-ir.md` §4, accepted by all three members, kept by
//! §10.5): **a rule of `place_reads` exists only to keep a read exact or
//! within its budget; a rule that only makes a correct plan faster belongs
//! in that relation's SQL variant, proved by `EXPLAIN ANALYZE`.**
//!
//! The compiled core (unit A4, `crate::statement::compiled`) reads a core
//! from the placed plan.  `askl explain`
//! prints it (`crate::explain`), placed with the probes the execution made.

pub mod budgets;
pub(crate) mod build;
pub mod estimate;
pub mod place;

#[cfg(test)]
mod count_test;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

pub use budgets::Budgets;
pub use place::{place_reads, Placed};

use crate::statement::Role;
use index::edge::Edge;

/// A value of the plan, by its number: `%n`.
pub type Value = usize;

/// What a row of a value is (`7-ir.md` §2, the user's four types).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RowType {
    /// A name: path, type, project.
    Symbol,
    /// One definition or declaration of a symbol: its object, its interval.
    Instance,
    /// A file.
    Object,
    /// One token that refers to a symbol.
    Reference,
}

impl RowType {
    pub fn word(self) -> &'static str {
        match self {
            RowType::Symbol => "Symbol",
            RowType::Instance => "Instance",
            RowType::Object => "Object",
            RowType::Reference => "Reference",
        }
    }
}

/// How a statement stands to its parent, as the plan reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Required or optional, as its role says.
    Plain,
    /// Written with `some`: required whatever it names.
    Some,
    /// Written with `no`: a component of its own, resolved by itself; its
    /// line is an [`Op::Antijoin`] on the parent, not a condition.
    No,
    /// Written with `forced`: its line is drawn and requires nothing.
    Drawn,
}

/// One statement: its own read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementOp {
    /// The top-level statement it is written in, by position (0 is the
    /// first written).
    pub tree: usize,
    /// The statement whose braces hold it; `None` at top level.
    pub parent: Option<Value>,
    pub role: Role,
    pub kind: Kind,
    /// Some word that is not a source names a start: a name or a glob, as a
    /// test of its own or after `where`.  What its own read can be driven by
    /// when no operand drives it.
    pub tests_name: bool,
    /// What its own read selects, as the words show it ([`Words`]): what the
    /// estimator compares two statements' own rows by (law 2, unit E3).
    /// `None` where the IR was not built from a parse.
    pub words: Option<Words>,
    /// Written with `quiet`: computed, not drawn.  The plan does not read it.
    pub quiet: bool,
    /// Its set operands, in the order written.
    pub operands: Vec<Value>,
    /// Its words, for the stop's message.
    pub text: String,
}

/// A statement's own rows as its words say them, syntactically (unit E3,
/// law 2 of `17-estimator.md` §1): the rows of the union of its sources that
/// pass every one of its conjuncts.  Nothing here reasons about what a word
/// means; two words are the same word when they are written the same.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Words {
    /// Every condition a row of its own read must meet, each as written:
    /// the tests that hold for it (its own and those of its block's
    /// `context` lines that its own did not replace; no source, and not the
    /// unit a statement that wrote no test gets) and the terms of its hidden
    /// set, folded as the hidden set is (`statement::hidden::compile`).
    pub conjuncts: BTreeSet<String>,
    /// Its sources, joined by `union`, each as written (a label use with
    /// the statement that defines it); `None` when it reads `all`: it wrote
    /// no source, or `all` is among them (a union with `all` is `all`).
    pub sources: Option<BTreeSet<String>>,
}

impl Words {
    /// NO LARGER BY ITS WORDS (law 2): every conjunct of `other` is one of
    /// these, and these sources are no larger than `other`'s (`other` reads
    /// `all`, the largest source, or each of these sources is one of
    /// `other`'s, whose union is no smaller than any of its parts).  So
    /// every row of a read of these words is a row of a read of `other`'s.
    pub fn no_larger_than(&self, other: &Words) -> bool {
        let sources = match (&self.sources, &other.sources) {
            (_, None) => true,
            (None, Some(_)) => false,
            (Some(mine), Some(theirs)) => mine.is_subset(theirs),
        };
        sources && other.conjuncts.is_subset(&self.conjuncts)
    }
}

/// One line of a core: the child is reached from the parent along `edge`.
/// As a read of its own, the child's rows that relate to some row of the
/// parent (a semi-join through the edge's conversions).
///
/// A LINE CARRIES ITS EXPRESSION IN PLACE OF A ROW TEST WHERE IT IS MORE
/// THAN ONE (`pair`, `DECISIONS.md` "The pair test"): `calls and writes`,
/// `refs and not calls`, `has and not refs` are true of a pair, one parent
/// instance and one target symbol over all the lines between them, and no
/// row decides them.  `edge` is then the rows the pairs are made of
/// ([`index::edge::EdgeNf::reads`]), and the engine refuses the line when
/// the query runs, until its read exists (units PA2 and TT1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConditionOp {
    pub parent: Value,
    pub child: Value,
    pub edge: Edge,
    pub pair: Option<std::sync::Arc<index::edge::PairExpr>>,
}

impl ConditionOp {
    /// The line from `parent` to `child` along `expr`: its row test, and
    /// the expression where it is more than one.
    pub fn along(parent: Value, child: Value, expr: &index::edge::EdgeExpr) -> ConditionOp {
        ConditionOp {
            parent,
            child,
            edge: expr.row_test(),
            pair: expr.pair().cloned(),
        }
    }
}

/// Where a set operand's rows come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// A label use: the value of the statement that defines it (in an
    /// earlier top-level statement: the label order), as symbols.
    Label { provider: Option<Value> },
    /// `search(…)`, `loc(…)`, `layer { }`: rows materialised into a layer
    /// before the statement is read.
    Materialised,
    /// `all`: every row; never read by itself.
    All,
}

/// One set operand: a source of a statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperandOp {
    pub statement: Value,
    pub source: Source,
    /// As written.
    pub text: String,
}

/// One set step of a statement's head (`DECISIONS.md` "The set steps"):
/// `union`, `minus` or `intersect` over two values, each an operand or an
/// earlier step of the same statement.  `minus` and `intersect` compare a
/// row by its symbol, or, with `instances( … )` on the right side
/// (`by_rows`), by the row itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetStepOp {
    pub statement: Value,
    pub word: crate::verb::SetWord,
    pub left: Value,
    pub right: Value,
    pub by_rows: bool,
}

/// What an instruction computes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Statement(StatementOp),
    Condition(ConditionOp),
    /// The line of a `no` child (`DECISIONS.md` §4j): the parent keeps a
    /// row only when no line `edge` admits runs from it to a row the child
    /// ended with.  The child's component is resolved first, by itself; the
    /// test removes rows of the parent and adds none.
    Antijoin(ConditionOp),
    Operand(OperandOp),
    SetStep(SetStepOp),
}

impl Op {
    /// The row type of the value.
    pub fn row_type(&self) -> RowType {
        match self {
            Op::Statement(_) | Op::Condition(_) | Op::Antijoin(_) => RowType::Instance,
            // The engine passes a label as its symbols today (`7-ir.md` §2:
            // "labels hold symbol ids").
            Op::Operand(OperandOp {
                source: Source::Label { .. },
                ..
            }) => RowType::Symbol,
            Op::Operand(_) | Op::SetStep(_) => RowType::Instance,
        }
    }
}

impl ConditionOp {
    /// The row types its read visits: references for a reference word,
    /// instances for containment.
    pub fn visits(&self) -> Vec<RowType> {
        let mut rows = Vec::new();
        if self.edge.refs().is_some() {
            rows.push(RowType::Reference);
        }
        if self.edge.has() {
            rows.push(RowType::Instance);
        }
        rows
    }
}

/// One numbered instruction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instruction {
    pub value: Value,
    pub op: Op,
}

/// The IR of a query's statements, unfused: instructions in the order of
/// their numbers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ir {
    instructions: Vec<Instruction>,
}

impl Ir {
    /// The IR of these instructions.  Numbers are distinct and ascending.
    pub fn new(instructions: Vec<Instruction>) -> Self {
        assert!(
            instructions.windows(2).all(|w| w[0].value < w[1].value),
            "instructions are numbered in ascending order"
        );
        Self { instructions }
    }

    pub fn instructions(&self) -> &[Instruction] {
        &self.instructions
    }

    pub fn get(&self, value: Value) -> Option<&Op> {
        self.instructions
            .binary_search_by_key(&value, |i| i.value)
            .ok()
            .map(|at| &self.instructions[at].op)
    }

    pub fn statement(&self, value: Value) -> Option<&StatementOp> {
        match self.get(value) {
            Some(Op::Statement(s)) => Some(s),
            _ => None,
        }
    }

    /// The statements, in order.
    pub fn statements(&self) -> impl Iterator<Item = (Value, &StatementOp)> {
        self.instructions.iter().filter_map(|i| match &i.op {
            Op::Statement(s) => Some((i.value, s)),
            _ => None,
        })
    }

    /// The conditions, in order.
    pub fn conditions(&self) -> impl Iterator<Item = (Value, &ConditionOp)> {
        self.instructions.iter().filter_map(|i| match &i.op {
            Op::Condition(c) => Some((i.value, c)),
            _ => None,
        })
    }

    /// Whether statement `value` is written with `no` or lies in the braces
    /// of one, at any depth (`DECISIONS.md` §4j): it is read only as the
    /// test of an antijoin.
    pub fn under_no(&self, value: Value) -> bool {
        self.statement(value)
            .is_some_and(|s| s.kind == Kind::No || s.parent.is_some_and(|p| self.under_no(p)))
    }

    /// The antijoins (the lines of `no` children), in order.
    pub fn antijoins(&self) -> impl Iterator<Item = (Value, &ConditionOp)> {
        self.instructions.iter().filter_map(|i| match &i.op {
            Op::Antijoin(c) => Some((i.value, c)),
            _ => None,
        })
    }

    pub fn operand(&self, value: Value) -> Option<&OperandOp> {
        match self.get(value) {
            Some(Op::Operand(o)) => Some(o),
            _ => None,
        }
    }

    /// The top-level statement an instruction is written in, by position:
    /// a condition's is its child's, an operand's its statement's.
    pub fn tree_of(&self, value: Value) -> Option<usize> {
        let statement = match self.get(value)? {
            Op::Statement(s) => return Some(s.tree),
            Op::Condition(c) | Op::Antijoin(c) => c.child,
            Op::Operand(o) => o.statement,
            Op::SetStep(o) => o.statement,
        };
        self.statement(statement).map(|s| s.tree)
    }
}

/// A bounded count: exact, or more than a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    Exact(u64),
    MoreThan(u64),
}

impl Count {
    /// Whether what was counted fits `budget`: `Some(true)` when it does,
    /// `Some(false)` when it does not, `None` when the count stopped below
    /// the budget (a probe capped at 1,000 says nothing of 500,000).
    /// The verdict is the estimator's ([`estimate::walk_work`], unit E1).
    pub fn fits(self, budget: u64) -> Option<bool> {
        estimate::walk_work(Some(self), budget).fits()
    }

    /// For ordering sides: an exact count by itself, "more than m" after
    /// every exact count up to m.
    pub(crate) fn rank(self) -> (u64, bool) {
        match self {
            Count::Exact(n) => (n, false),
            Count::MoreThan(m) => (m, true),
        }
    }

    /// The count as `askl explain` prints it: `N`, or `N+` for "more
    /// than N".
    pub fn atom(self) -> String {
        match self {
            Count::Exact(n) => n.to_string(),
            Count::MoreThan(m) => format!("{m}+"),
        }
    }
}

impl From<index::db_diesel::BoundedCount> for Count {
    fn from(count: index::db_diesel::BoundedCount) -> Self {
        match count {
            index::db_diesel::BoundedCount::Exact(n) => Count::Exact(n),
            index::db_diesel::BoundedCount::MoreThan(m) => Count::MoreThan(m),
        }
    }
}

/// Which end of a line a walk starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum End {
    /// From the parent's rows: what they hold, what they refer to (an
    /// extent walk).
    Parent,
    /// From the child's rows: what holds them, what refers to them (for a
    /// reference word, a walk from a target).
    Child,
}

/// Which relation a walk reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Arm {
    References,
    Containment,
}

/// A walk along one line: from which end, through which relation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Walk {
    pub from: End,
    pub arm: Arm,
}

/// What the probes and the count reads found, bounded.  Every count is
/// optional: what was not counted is not known.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    /// A statement read by itself, on its own words (the wave-0 probe: an
    /// instruction "by itself", `7-ir.md` §10.2), or an operand's value.
    pub own: BTreeMap<Value, Count>,
    /// A walk along a condition's line, by the count read.
    pub walks: BTreeMap<(Value, Walk), Count>,
    /// What the stages of a core too big for one read found of its
    /// statements so far (unit G1a, [`place::Placed::staged`]): the
    /// placement places the next round from them.  Empty for every core
    /// that fits one read.
    pub stages: BTreeMap<Value, StageCount>,
}

/// What a stage found of one statement of a core read in stages (unit
/// G1a).  Its rows' count is in [`Counts::own`]: exact when whole, more
/// than what was kept when cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageCount {
    /// Read by itself, bound by its whole neighbours, and whole: its rows
    /// are known exactly and bound into later reads as ids.
    Whole,
    /// Read by itself (or in a ring, unit G1b), bound by the whole
    /// neighbours `from`, and cut: not trusted as a set, read again only
    /// once a neighbour beyond `from` is whole.  `ring`: the statements
    /// (other than the whole ones bounding them) of the largest ring read
    /// around it and found cut ([`place::Ring`]); a ring is not read again
    /// on them, only a larger one.
    Cut {
        from: BTreeSet<Value>,
        ring: Option<BTreeSet<Value>>,
    },
    /// Handed on cut: what it kept is bound into later reads as a test of
    /// its rows, a lower bound, and every statement of its core is cut.
    Handed,
}
