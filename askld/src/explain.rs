//! `askl explain`: what the engine built from one query and what it did with
//! it on the database, printed as numbered values, in two parts.
//!
//! THE LAW: **the IR part is everything the parsed query determines; the
//! execution part is everything that happened on the database, printed in
//! the order it happened.**  The IR part ([`IrPart`]) is built by
//! [`crate::plan::build::of_query`], from the parse alone, with no database;
//! the execution starts from the same function and keeps what it returned
//! ([`ExecutionContext::ir`]), so the IR part of an executed query is, byte
//! for byte, the IR part printed from a fresh parse of it (held by the
//! tests).  The execution part ([`Execution`]) is rendered from what the
//! execution left behind and nothing else: the request's probe facts
//! ([`crate::statement::probe::ProbeFacts`]), the placement the engine made
//! of each tree, as it kept it
//! ([`crate::statement::compiled::CompiledFacts::placements`]), what the
//! compiled cores read and kept, each statement's final selection, the SQL
//! trace of the request (every statement it issued, with who it was issued
//! for: [`index::db_diesel::sql_trace::Issuer`]) and the answer.  It
//! computes nothing the engine did not.  The server answers `POST
//! /query?format=explain` with it (`text/plain`); the tests keep snapshots
//! of it ([`Style::Snapshot`]).
//!
//! A value is written `%n = …`; values are numbered in the order they are
//! printed, the IR's first, so the IR's numbers do not depend on the run
//! and an execution line names an IR value (a statement, a condition, an
//! operand), a probe or a compiled read by number.  A placed read is named
//! `Rk`.
//!
//! ## The format
//!
//! ```text
//! askl explain
//! query:
//!    1 | mod("modx") { some { "lock" } }
//!
//! == IR ==
//! %1 = statement `mod("modx") { … }` line 1 : Set<Instance>
//!      in       top level
//!      role     required: names a start
//!      own      mod("modx")
//!      relates  nothing (top level)
//!      context  nothing carried
//! %2 = statement `some { … }` line 1 : Set<Instance>
//!      in       %1
//!      some     required, whatever it names
//!      role     required: some
//!      own      nothing
//!      relates  has or refs (bare)
//!      context  nothing carried
//! %3 = statement `"lock"` line 1 : Set<Instance>
//!      …
//! %4 = condition %2 in %1: has or refs : Set<Instance>, visits Reference, Instance
//! %5 = condition %3 in %2: has or refs : Set<Instance>, visits Reference, Instance
//! core %1 %2 %3, lines %4 %5
//!
//! == execution ==
//! limits: read cap 5, probe cap 5, edge cap 0
//! budgets: target walk 30000 references, extent walk 500000 rows, 16 tests, 8 deep
//!
//! preparation:
//! %6 = read: cached_read plain #bfc7f4e051b644ca no limit
//!
//! start of %1:
//! probes:
//! %7 = probe of %1, attempt 1, round 0: own words -> resolved : Set<Instance, whole> 1
//! %8 = read for %1, probe %7: cached_read plain #dca488b56bf01fed limit 6 rows 1 : whole
//! %9 = probe of %3, attempt 1, round 0: own words -> resolved : Set<Instance, whole> 1
//! %10 = read for %3, probe %9: cached_read plain #ae555f65db1549f2 limit 6 rows 1 : whole
//! counts:
//! %11 = read for %1, count of a walk: cached_read plain #67441becfeb15015 no limit
//! …
//! placement:
//! core %1 %2 %3; root %1, the smallest whole statement whose walks fit their budgets (1; its largest walk counted 10 of 500000)
//! R1 = read of %1: its own words : whole
//! R2 = read of %3: its own words : whole
//! R3 = read of %4: walk from %1 (refs extent walk, 500000 references, counted 1; has extent walk, 500000 instances, counted 10) : whole
//!      test %2, depth 1
//!      test %5, depth 2
//!      ids of %3, fenced
//!
//! worklist of %1:
//! compiled:
//! core %1 %2 %3; read from root %1
//! %14 = compiled read of the core from %1: walked outward keeping pairs, survivors kept inward, each statement read back out from what its neighbour kept
//!      %1: its ids read whole : kept Set<Instance, whole> 1
//!      %2: walked along %4, read back out from what was kept of %1 : kept Set<Instance, whole> 1
//!      %3: its ids read whole, tested along %5 both ways, read back out against what was kept of %2 : kept Set<Instance, whole> 1
//! %15 = read for %1, compiled read %14: cached_read plain #b95884257f7eaf9d no limit
//! %16 = read for %1, rows of compiled read %14: cached_read persistent #17adc25f033687c1 limit 6 rows 0 : whole
//! …
//!
//! results:
//! %1 : Set<Instance, whole> 1 (1 symbol)
//! %2 : Set<Instance, whole> 1 (1 symbol)
//! %3 : Set<Instance, whole> 1 (1 symbol)
//!
//! after the statements:
//! %28 = read for the answer: cached_read persistent #1dd4e09a966a2651 no limit
//! %29 = read for the answer: cached_read persistent #4ef2decde04c65a1 no limit
//!
//! answer:
//!      3 instances of 3 symbols, 2 references drawn as 2 edges, 1 containment edge
//! warnings:
//!      none
//! ```
//!
//! Timed (what the server answers: [`Execution::elapsed`] is given), each
//! read ends with how long it took, and the explanation with the request's
//! time and its slowest reads:
//!
//! ```text
//! %8 = read for %1, probe %7: cached_read plain miss #dca488b56bf01fed limit 6 rows 1 : whole, 0.412 ms
//! …
//! warnings:
//!      none
//!
//! time:
//!      request 880.412 ms; 21 statements took 2869.375 ms in all (they may overlap)
//! slowest:
//!      %17 221.740 ms for %1, rows of compiled read %14: cached_read persistent #7094a47168d73c64
//!      …
//! ```
//!
//! The first line, then `query:`, the query with its line numbers: every
//! `line N` below is one of these.
//!
//! ### The IR part
//!
//! `== IR ==`, then every instruction of the IR in number order, then one
//! line per core.  Nothing in it is a fact of a run: no mode, no count, no
//! root, no placed read, no probe, no read, no time.
//!
//! - **A statement** (`%n = statement … : Set<Instance>`), every statement
//!   of the query in pre-order (a statement, then the statements of its
//!   braces): its own words (`{ … }` stands for its braces), the line they
//!   start on, and its row type, with no mode (a mode says what a read
//!   returned; nothing of the IR has been read).  Then its record: `in` the
//!   statement whose braces hold it (or `top level`); `quiet` when the
//!   statement is written with `quiet`, computed and not drawn, its braces
//!   neither (decision 23); `drawn` for a statement written with `forced`;
//!   `some` for a statement written with `some`; `role` required or
//!   optional (a statement is required when it names a start, is written
//!   with `some`, or lies between two that do; the required statements of a
//!   top-level statement are its core; every other statement is optional),
//!   and for a required one which part of the rule made it so (`names a
//!   start`, `some`, `between two that start`; decision 7); `own` the terms
//!   it wrote itself; `relates` its relationship to the statement it is in:
//!   the words that asked for it with their line, and `carried` when it
//!   reaches the braces below too, or `bare` with the edge read when no word
//!   was written; `context` the record of its block, what the `context`
//!   lines of the blocks around it hold for it: the settings in force by
//!   kind (`project`, `type`, `package`, `relationship`; a setting cancelled
//!   by `any(kind)` is the setting of its kind), then the hidden list and
//!   what is shown again, outside in (`hidden: hide(…)`, `shown again:
//!   unhide(…)` or `shown again: unhide`), the limits and a nesting marker,
//!   one per line as `line N  kind: term`, or `nothing carried`.
//! - **A `context` line** (`%n = context line `…` line N`): numbered among
//!   the statements, where it is written, and no instruction of the IR: no
//!   record, no role, no type.  What it holds shows in the records of the
//!   statements it holds for.
//! - **A condition** (`%n = condition %c in %p: <edge> : Set<Instance>,
//!   visits …`): the line by which `%c` is reached from `%p`, both of a
//!   core, as a read of its own, and the row types that read visits.
//! - **An operand** (`%n = operand of %s: `#x`, the value of %d :
//!   Set<Symbol>`): a source of a statement; a source that is not a label
//!   is `materialised into a layer`, `all` is `every row`.
//! - **A core** (`core %1 %2 %3, lines %4 %5`): the required statements of
//!   one top-level statement joined by their conditions, and those
//!   conditions; a drawn statement is not joined to its parent.  Read from
//!   the IR alone ([`crate::plan::place::cores`]); the placement chooses
//!   each core's root.
//!
//! ### The execution part
//!
//! `== execution ==`, then the request's caps and budgets, then what the
//! engine did, in the order it did it.  A heading is printed only when
//! something stands under it; a tree the run did nothing for (a `context`
//! line) prints none.
//!
//! - `limits:` the request's read cap (a read cut at it is `cut`), probe cap
//!   (a probe resolves at most this many instances) and per-node edge cap
//!   (`0`: none).
//! - `budgets:` the budgets the plan is placed under
//!   ([`crate::plan::Budgets`]): a walk from a target in references, an
//!   extent walk in rows, K tests and D levels in one read.
//! - `preparation:` the reads issued before the query ran: the root layers.
//! - `start of %t:` for each top-level statement `%t`, in the order written,
//!   what the engine did to start its tree (`compute_roots`):
//!   `materialise:` the reads that made its ephemeral layers (phase M);
//!   `probes:` wave 0, each probe followed by its reads; `counts:` the walks
//!   counted to choose a compiled core's root (unit A4d); `placement:` the
//!   placement the engine made of the tree right after them, as it kept it
//!   (none for a tree it did not place: the execution failed before it, or
//!   the compiled core is switched off, `ASKL_COMPILE_CORE=off` until unit
//!   A7); `refinement:` the later probe rounds, each probe followed by its
//!   reads; `own reads:` its statements' own reads (phase R).
//! - `worklist of %t:` for each top-level statement, in the order written,
//!   what its worklist did (`run_worklist`), after every tree has started:
//!   `compiled:` each core the compiled core took (the default since unit
//!   A6), its compiled read and what it kept, then that read's statements,
//!   and each core it left to the worklist with why; `notifications:` the
//!   reads made when a neighbour's selection changed.
//! - `results:` each statement's value, the instances it selected in the
//!   end, as `Set<Instance, whole>` or `Set<Instance, cut>` (a limit cut
//!   something out of it) with the count and the symbols; a statement the
//!   run never reached is not listed.
//! - `after the statements:` the reads issued once every statement ran:
//!   `for the notices` (the warnings and notices said once every statement
//!   ran) and `for the answer` (the edges and the containment drawn between
//!   the answer's rows).
//! - `answer:` the engine's answer, before the request's per-statement
//!   symbol cap and listing cap are applied (they are applied when the
//!   response is assembled, which `format=explain` does not do), and
//!   `warnings:` its warnings in the order they are shown, each with its
//!   kind, line and words.  A query that failed while executing ends with
//!   `error:` and the message instead; what ran before the failure is
//!   printed above it.
//! - Timed only: `time:`, the request's wall time (the preparation and the
//!   run, as the server measured them), how many statements are printed and
//!   what they took summed (statements of one request run concurrently, so
//!   the sum is more than the wall time when they overlap, and `N never
//!   finished` when some did not), and `slowest:`, the five statements that
//!   took longest (ties by number), each as its value number, its time, who
//!   it was for (as its line says, `for no statement` for one outside every
//!   statement's work), its path, its cache branch and its shape: the
//!   statement to look at first, found by one request.
//!
//! The line formats under those headings:
//!
//! - **A probe** (`%n = probe of %s, attempt a, round r: …`): the
//!   statement probed, the attempt's number among that statement's
//!   attempts, the round (0 is wave 0), how it was asked (`own words`;
//!   `role %m (k instances) through refs, has`: one resolved neighbour bound
//!   in, one probe per relation the edge accepts; `walk %d (k instances),
//!   test %t (k instances), …`: one neighbour walked, the others tested per
//!   row), and its outcome: `resolved : Set<Instance, whole> N`, the exact
//!   instance set, or `capped at C : Set<Instance, cut>`.
//! - **A read** (`%n = read for %s, step: …`): one SQL statement the engine
//!   issued for statement `%s`, in step `materialise` (its ephemeral
//!   layers), `probe %p`, `count of a walk`, `own read` (phase R),
//!   `compiled read %c` (the read of a compiled core, issued for its root),
//!   `rows of compiled read %c` (what that read kept of the statement, read
//!   back with its families) or `notified by %m` (a notification from `%m`
//!   changing its selection); `read for the notices`, `read for the
//!   answer`, or `read:` for one issued outside every statement's work.
//!   Then the path (`cached_read`, `direct_load`, `fetch_more`,
//!   `layer_populate`: a statement of a layer's populate transaction is a
//!   `populate` value, not a `read`), the cache branch of a cached read,
//!   whether the result cache answered it (`hit` / `miss`; live only), the
//!   shape (`#` and the first 16 hex digits of the SHA-256 of its text, as
//!   the golden files and `perf/` name it), and, for a read whose rows the
//!   engine compares with a limit, `limit L rows R` and its mode: `whole`,
//!   or `cut unordered` / `cut ordered` when it returned as many rows as its
//!   limit (N8's marks).  `no limit` for the others: they return what they
//!   ask for, and some are existence checks.  Timed, `, T ms` at the end,
//!   how long the engine waited for it ([`SqlRecord::took_us`],
//!   milliseconds to the microsecond; a cache hit is near zero; `? ms` for
//!   one whose future never finished).
//! - **The placement**: one line per core placed, `core <statements>;
//!   <root>`, its root with the reason (`the smallest whole statement (N)`,
//!   the smallest whose walks fit their budgets with the largest walk
//!   counted, the one whose walks take the smaller share of their budgets,
//!   or with none whole the smallest that names a start, or the first when
//!   nothing was counted).  Then the reads of the tree, in the order they
//!   can run, `Rk = read of %v[ before its statement| after the core]:
//!   <driver> : <mode>`: the driver is `its own words`, `the ids of %o` /
//!   `the union of %o %p` (its operands), `the value of %d, read whole` (a
//!   label's), `its layer`, `walk from %x (<arm>; …)` with each arm's
//!   relation, kind (`target` or `extent`), budget in the rows it visits,
//!   `fenced`, and its count when one was made, or `what was kept of %p` (an
//!   optional statement); the mode is `whole`, `cut, a lower bound` or
//!   `decided when read` (not counted to its budget).  Under a read: `test
//!   %v, depth d` for each instruction fused into it, `ids of %v[, fenced]`
//!   for each whole value bound into it that does not drive it.  Then `not
//!   placed:` (what a core that stopped left) and `stop:` with each stop's
//!   sentence.
//! - **A compiled core**: `core <statements>; read from root %r`, then the
//!   compiled read as a value (`%n = compiled read of the core from %r: …`)
//!   and, per statement, how it was read and what was kept of it (`kept
//!   Set<Instance, whole> N`, `, a lower bound` when cut), and for an empty
//!   core the line its facts name (`emptied along %l: said on %s, naming
//!   %m`).  A core the compiled core left to the worklist: `core
//!   <statements>: answered by the worklist: <why>`.
//!
//! ## In part
//!
//! [`Sections::Ir`] (`sections=ir`) prints the IR part alone, from `== IR
//! ==` to its last core line: no first line, no query (the IR names the
//! query's lines by number), no execution.  The server computes it from the
//! parse alone ([`IrPart::of_query`]): no database, no run, so a query that
//! would fail while executing, or run out of time, has its IR all the same,
//! and a project that is not indexed is not checked.  A query that does not
//! parse, or is refused before its IR (a top-level statement that names
//! nothing), is its `error:` alone.  [`Sections::All`] (the default) prints
//! everything; a query with no IR is the first line and its `error:`.
//!
//! ## Snapshots
//!
//! [`Style::Snapshot`] prints what is the same from run to run on a shared
//! test database, as the golden files do: whether the result cache answered
//! a read is left out (the cache's history decides it), so are the
//! statements of a layer's populate transaction and the LRU touch of the
//! layers found (they run only for the first query that needs the layer),
//! and the reads under one heading are sorted (a compiled read before the
//! rows read back of it, the notices before the answer, then by statement,
//! then by line; statements of joined futures are issued in the order their
//! connections come); each probe still comes before its reads.  The live
//! style keeps the order the reads were issued in.  Nothing ephemeral is
//! printed in either style: no ids, no binds.  Times are printed only when
//! the caller gives the request's wall time ([`Execution::elapsed`]; the
//! server always does): the snapshots give none, except the one that holds
//! the timed format, which gives a fixed wall time and fixed per-statement
//! times in place of the measured ones.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::rc::Rc;

use index::db_diesel::sql_trace::{Issuer, SqlPath, SqlRecord, Step};
use index::db_diesel::Operand;
use index::edge::Edge;

use crate::execution_context::{statement_key, Asked, BoundNeighbour, ExecutionContext, RoleKind};
use crate::parser::Rule;
use crate::plan::Ir;
use crate::span::Span;
use crate::statement::context::InForce;
use crate::statement::{ExecutionResult, Role, Statement};
use crate::verb::{Dimension, Hiding};

/// What is printed of what may differ between two runs of one query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// Everything, each value's reads in the order they were issued: what
    /// the server answers.
    Live,
    /// What is the same from run to run (see the module's documentation).
    Snapshot,
}

/// Which parts are printed (`sections=` on `/query?format=explain`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sections {
    /// The IR part alone: the `== IR ==` block, from the parse; for a query
    /// that does not parse or is refused before its IR, its `error:` alone.
    Ir,
    /// Everything (the default): the first line, the query, the IR part and
    /// the execution part.
    All,
}

impl Sections {
    /// The value of `sections=`: absent is [`Sections::All`].
    pub fn from_name(name: Option<&str>) -> Result<Sections, String> {
        match name {
            None | Some("all") => Ok(Sections::All),
            Some("ir") => Ok(Sections::Ir),
            Some(other) => Err(format!(
                "unknown sections '{other}'; expected 'ir' or 'all'"
            )),
        }
    }
}

/// The IR part of an explanation: everything the parsed query determines.
/// Built from the parse alone ([`IrPart::of_query`]) or taken from the
/// execution, which starts from the same function
/// ([`IrPart::of_executed`]); either way it holds nothing of a run.
pub struct IrPart {
    query: String,
    /// The parsed query: its root statement.
    root: Rc<Statement>,
    /// Every statement in pre-order (the root left out), `context` lines
    /// among them: statement `i` is value `%(i+1)`.
    statements: Vec<Rc<Statement>>,
    ir: Ir,
    /// The top-level statement each statement is written in, by position
    /// among the top-level statements: one per statement, as `statements`.
    trees: Vec<usize>,
}

impl IrPart {
    /// The IR part of `query`, whose parse is `root`, from the parse alone
    /// ([`crate::plan::build::of_query`]): no database.  `root` must be a
    /// fresh parse (the function writes the statements' records: the
    /// dependency graph and the roles).  `Err` is the refusal of a query
    /// refused before its IR.
    pub fn of_query(query: &str, root: &Rc<Statement>) -> Result<IrPart, pest::error::Error<Rule>> {
        let (statements, ir, _) = crate::plan::build::of_query(root)?;
        Ok(IrPart::new(query, root, statements, ir))
    }

    /// The IR part of an executed query: the IR the execution started from
    /// ([`ExecutionContext::ir`]); `None` when the query was refused before
    /// its IR.
    pub fn of_executed(
        query: &str,
        root: &Rc<Statement>,
        ctx: &ExecutionContext,
    ) -> Option<IrPart> {
        let ir = ctx.ir.clone()?;
        let mut statements = Vec::new();
        let _ = crate::scope::visit::<_, ()>(root.scope(), &mut |s| {
            statements.push(s);
            Ok(true)
        });
        Some(IrPart::new(query, root, statements, ir))
    }

    fn new(query: &str, root: &Rc<Statement>, statements: Vec<Rc<Statement>>, ir: Ir) -> IrPart {
        let root_key = statement_key(root);
        let number: HashMap<usize, usize> = statements
            .iter()
            .enumerate()
            .map(|(i, s)| (statement_key(s), i))
            .collect();
        let mut trees: Vec<usize> = Vec::with_capacity(statements.len());
        let mut tops = 0;
        for s in &statements {
            let parent = s
                .written_parent()
                .map(|p| statement_key(&p))
                .filter(|key| *key != root_key)
                .and_then(|key| number.get(&key).copied());
            let tree = match parent {
                Some(p) => trees[p],
                None => {
                    tops += 1;
                    tops - 1
                }
            };
            trees.push(tree);
        }
        IrPart {
            query: query.to_string(),
            root: root.clone(),
            statements,
            ir,
            trees,
        }
    }

    /// Each statement's value number, by identity ([`statement_key`]).
    fn numbers(&self) -> HashMap<usize, usize> {
        self.statements
            .iter()
            .enumerate()
            .map(|(i, s)| (statement_key(s), i + 1))
            .collect()
    }

    /// The tree (by position) of statement value `%v`.
    fn tree_of(&self, v: usize) -> Option<usize> {
        v.checked_sub(1).and_then(|i| self.trees.get(i)).copied()
    }

    /// The value number of each tree's top-level statement, by position.
    fn tops(&self) -> Vec<usize> {
        let mut tops = Vec::new();
        for (i, tree) in self.trees.iter().enumerate() {
            if *tree == tops.len() {
                tops.push(i + 1);
            }
        }
        tops
    }

    /// The first number after the IR's: the execution numbers on from it.
    fn next_value(&self) -> usize {
        let last = self.ir.instructions().last().map_or(0, |i| i.value);
        last.max(self.statements.len()) + 1
    }

    /// The IR block, from `== IR ==` to its last core line: every
    /// instruction in number order (the statements and the `context` lines
    /// in pre-order, then the conditions and the operands), then one line
    /// per core.
    pub fn render(&self) -> String {
        use crate::plan::{Op, Source};

        let number = self.numbers();
        let name = |key: usize| match number.get(&key) {
            Some(n) => format!("%{n}"),
            None => "%?".to_string(),
        };
        let mut out = String::from("== IR ==\n");
        for (i, s) in self.statements.iter().enumerate() {
            if s.is_context_line() {
                let words = s.command().query_statement_span();
                let _ = writeln!(
                    out,
                    "%{} = context line `{}` line {}",
                    i + 1,
                    crate::plan::build::statement_text(s),
                    line(words)
                );
            } else {
                statement(&mut out, &self.root, i + 1, s, &name);
            }
        }
        for instruction in self.ir.instructions() {
            let row = instruction.op.row_type().word();
            match &instruction.op {
                Op::Condition(c) => {
                    let visits: Vec<&str> = c.visits().into_iter().map(|r| r.word()).collect();
                    let _ = writeln!(
                        out,
                        "%{} = condition %{} in %{}: {} : Set<{row}>, visits {}",
                        instruction.value,
                        c.child,
                        c.parent,
                        edge_words(c.edge),
                        visits.join(", ")
                    );
                }
                Op::Operand(o) => {
                    let source = match o.source {
                        Source::Label { provider: Some(p) } => format!("the value of %{p}"),
                        Source::Label { provider: None } => "a label not defined".to_string(),
                        Source::Materialised => "materialised into a layer".to_string(),
                        Source::All => "every row".to_string(),
                    };
                    let _ = writeln!(
                        out,
                        "%{} = operand of %{}: `{}`, {source} : Set<{row}>",
                        instruction.value, o.statement, o.text
                    );
                }
                Op::Statement(_) => {}
            }
        }
        for tree in 0..self.tops().len() {
            for (members, lines) in crate::plan::place::cores(&self.ir, tree) {
                let lines: Vec<usize> = lines.iter().map(|(v, _)| *v).collect();
                let lines = if lines.is_empty() {
                    String::new()
                } else {
                    format!(", lines {}", numbered(&lines))
                };
                let _ = writeln!(out, "core {}{lines}", numbered(&members));
            }
        }
        out
    }
}

/// The execution part of an explanation: everything that happened on the
/// database, as the execution left it.
pub struct Execution<'a> {
    pub ctx: &'a ExecutionContext,
    /// The answer, or the message the execution failed with.
    pub outcome: Result<&'a ExecutionResult, &'a str>,
    /// What the request issued, in order.
    pub records: &'a [SqlRecord],
    /// The request's wall time.  Given, each read prints how long it took
    /// ([`SqlRecord::took_us`]) and the explanation ends with the request's
    /// time and its slowest reads; `None` prints no time (the snapshots).
    pub elapsed: Option<std::time::Duration>,
}

/// One executed query's explanation: its IR part and its execution part.
pub struct Explanation<'a> {
    /// The IR the execution started from; `None` for a query refused
    /// before its IR (its execution's outcome says why).
    pub ir: Option<IrPart>,
    pub execution: Execution<'a>,
}

/// Where value bodies are indented to.
const INDENT: &str = "     ";

/// The line a span starts on, at its first written character.
fn line(span: &Span) -> usize {
    span.line()
}

/// The name a predicate kind is printed with.
fn kind_word(kind: Dimension) -> &'static str {
    match kind {
        Dimension::Project => "project",
        Dimension::All => "all",
        Dimension::Type => "type",
        Dimension::Package => "package",
    }
}

/// Every kind, in the order the record is printed.
const KINDS: [Dimension; 4] = [
    Dimension::Project,
    Dimension::Package,
    Dimension::Type,
    Dimension::All,
];

/// The edge a bare scope reads, in the query's words.
fn edge_words(edge: Edge) -> String {
    let mut words = Vec::new();
    if edge.has() {
        words.push("has".to_string());
    }
    if let Some(test) = edge.refs() {
        words.push(if test.is_every() {
            "refs".to_string()
        } else {
            format!("refs {test:?}")
        });
    }
    crate::relationship::join(words.iter().map(String::as_str))
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Values by number, `%a %b`.
fn numbered(values: &[usize]) -> String {
    values
        .iter()
        .map(|v| format!("%{v}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A set value: its row type, its mode and its size.
fn set_value(row: &str, cut: bool, len: usize) -> String {
    let mode = if cut { "cut" } else { "whole" };
    format!("Set<{row}, {mode}> {len}")
}

impl Explanation<'_> {
    /// The explanation, as text: every part.
    pub fn render(&self, style: Style) -> String {
        self.render_in(style, Sections::All)
    }

    /// The explanation, as text: the parts asked for.  A query refused
    /// before its IR is its error alone (after the first line, all of it).
    pub fn render_in(&self, style: Style, sections: Sections) -> String {
        let Some(ir) = &self.ir else {
            return refused_in(self.execution.outcome.err().unwrap_or_default(), sections);
        };
        if sections == Sections::Ir {
            return ir.render();
        }
        let mut out = String::from(HEADER);
        out.push_str("query:\n");
        for (at, text) in ir.query.lines().enumerate() {
            let _ = writeln!(out, "{:>4} | {text}", at + 1);
        }
        out.push('\n');
        out.push_str(&ir.render());
        out.push('\n');
        self.execution.render(&mut out, ir, style);
        out
    }
}

/// One statement instruction and its record: what the statement is
/// written as, never what it selected.
fn statement(
    out: &mut String,
    root: &Rc<Statement>,
    n: usize,
    statement: &Rc<Statement>,
    name: &dyn Fn(usize) -> String,
) {
    let command = statement.command();
    let words = command.query_statement_span();
    let _ = writeln!(
        out,
        "%{n} = statement `{}` line {} : Set<Instance>",
        crate::plan::build::statement_text(statement),
        line(words)
    );

    let parent = statement
        .written_parent()
        .map(|p| statement_key(&p))
        .filter(|key| *key != statement_key(root));
    let field = |out: &mut String, label: &str, text: &str| {
        let _ = writeln!(out, "{}", format!("{INDENT}{label:<8} {text}").trim_end());
    };
    field(
        out,
        "in",
        &parent.map_or_else(|| "top level".to_string(), name),
    );
    if statement.is_quiet() {
        field(out, "quiet", "computed, not drawn: its braces neither");
    }
    if let crate::statement::ChildKind::Drawn(line) = statement.kind() {
        field(
            out,
            "drawn",
            &format!(
                "a line from its parent, drawn by `{}`, that requires nothing",
                line.written()
            ),
        );
    }
    if let crate::statement::ChildKind::Some = statement.kind() {
        field(out, "some", "required, whatever it names");
    }
    // The role, and which part of the rule gave it
    // (`crate::statement::role`).
    field(
        out,
        "role",
        match statement.get_state().role {
            Role::Required if statement.names_a_start() => "required: names a start",
            Role::Required if statement.starts() => "required: some",
            Role::Required => "required: between two that start",
            Role::Optional => "optional",
        },
    );
    let own: Vec<&str> = command
        .own_terms()
        .map(|term| term.span().as_str().trim())
        .collect();
    field(
        out,
        "own",
        &if own.is_empty() {
            "nothing".to_string()
        } else {
            own.join(", ")
        },
    );

    let context = statement.context();
    let relationship = context.relationship();
    let relates = match relationship.in_force() {
        InForce::Written(setting) => format!(
            "{}, line {}{}",
            setting.value().written().unwrap_or_default(),
            line(setting.place()),
            if relationship.carries() {
                ", carried"
            } else {
                ""
            }
        ),
        InForce::Bare(_) if parent.is_none() => "nothing (top level)".to_string(),
        InForce::Bare(bare) => format!("{} (bare)", edge_words(bare.expr().row_test())),
    };
    field(out, "relates", &relates);

    let mut entries: Vec<String> = Vec::new();
    let mut entry = |kind: &str, place: &Span| {
        entries.push(format!(
            "line {}  {kind}: {}",
            line(place),
            place.as_str().trim()
        ));
    };
    for kind in KINDS {
        for setting in context.settings(kind) {
            entry(kind_word(kind), setting.place());
        }
    }
    if let Some(setting) = context.line_relationship() {
        entry("relationship", setting.place());
    }
    // The hidden list and what is shown again, in the order they apply
    // (farther out first, then as written): what a statement selects
    // under is folded from them in this order (`crate::statement::
    // hidden`).
    for setting in context.hiding() {
        match setting.value().hiding() {
            Some(Hiding::Hide { .. }) => entry("hidden", setting.place()),
            Some(Hiding::Unhide { .. }) => entry("shown again", setting.place()),
            None => {}
        }
    }
    for setting in context.limits() {
        entry("limits", setting.place());
    }
    for setting in context.labels() {
        entry("label", setting.place());
    }
    if let Some(setting) = context.nesting() {
        entry("nesting", setting.place());
    }
    if entries.is_empty() {
        field(out, "context", "nothing carried");
    } else {
        field(out, "context", "");
        for entry in entries {
            let _ = writeln!(out, "{INDENT}  {entry}");
        }
    }
}

/// The explanation of a query that could not be run at all (it does not
/// parse, it names a project that is not indexed, it is refused before its
/// IR): the error alone.
pub fn refused(message: &str) -> String {
    refused_in(message, Sections::All)
}

/// [`refused`], in the parts asked for: the IR part of a query that has no
/// IR is its error alone; all of it is the first line and the error.
pub fn refused_in(message: &str, sections: Sections) -> String {
    let mut out = String::new();
    if sections == Sections::All {
        out.push_str(HEADER);
    }
    error(&mut out, message);
    out
}

/// Where a read stands in the execution part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    /// Before the query ran (the root layers).
    Preparation,
    /// In a tree's start (`compute_roots`), by position: `materialise:`,
    /// `probes:` (wave 0), `counts:`, `refinement:`, `own reads:`.
    Start(usize, StartPart),
    /// In a tree's worklist (`run_worklist`): `compiled:`,
    /// `notifications:`.
    Worklist(usize, WorklistPart),
    /// After every statement: the notices, the answer, and anything that
    /// was issued for no statement once the query started.
    After,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartPart {
    Materialise,
    Probes,
    Counts,
    Refinement,
    Own,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorklistPart {
    Compiled,
    Notifications,
}

/// What the execution part prints as it goes: the next value number, the
/// numbers given to probes and compiled reads, and each read printed (for
/// the slowest).
struct Printer<'r> {
    style: Style,
    timed: bool,
    next: usize,
    /// Each statement's value number, by identity.
    number: HashMap<usize, usize>,
    /// Each probe's value, by its position among the request's probes.
    probe_number: HashMap<usize, usize>,
    /// Each compiled read's value, by its position among the request's
    /// compiled reads.
    compiled_number: HashMap<usize, usize>,
    printed: Vec<(usize, Shown<'r>)>,
}

impl<'r> Printer<'r> {
    fn name(&self, key: usize) -> String {
        match self.number.get(&key) {
            Some(n) => format!("%{n}"),
            None => "%?".to_string(),
        }
    }

    fn step_words(&self, step: Step) -> String {
        match step {
            Step::Materialise => "materialise".to_string(),
            Step::Probe(p) => match self.probe_number.get(&p) {
                Some(n) => format!("probe %{n}"),
                None => "probe %?".to_string(),
            },
            Step::Read => "own read".to_string(),
            Step::Count(_) => "count of a walk".to_string(),
            Step::Compiled(k) => match self.compiled_number.get(&k) {
                Some(n) => format!("compiled read %{n}"),
                None => "compiled read %?".to_string(),
            },
            Step::CompiledRows(k) => match self.compiled_number.get(&k) {
                Some(n) => format!("rows of compiled read %{n}"),
                None => "rows of compiled read %?".to_string(),
            },
            Step::Notify(from) => format!("notified by {}", self.name(from)),
            Step::Notices => "the notices".to_string(),
            Step::Answer => "the answer".to_string(),
        }
    }

    /// Print `records` as numbered reads: in the order issued live; in the
    /// snapshot style by statement, then by step (a compiled read before
    /// the rows read back of it, the notices before the answer), then by
    /// text.
    fn reads(&mut self, out: &mut String, records: Vec<&'r SqlRecord>) {
        let mut lines: Vec<((usize, usize), Shown<'r>)> = records
            .into_iter()
            .map(|record| {
                let issuer = record.issuer;
                let statement = issuer
                    .and_then(|Issuer { statement, .. }| {
                        statement.and_then(|s| self.number.get(&s))
                    })
                    .copied();
                let head = match (statement, issuer) {
                    (Some(n), Some(issuer)) => {
                        format!("for %{n}, {}", self.step_words(issuer.step))
                    }
                    (None, Some(issuer)) => format!("for {}", self.step_words(issuer.step)),
                    (_, None) => String::new(),
                };
                let rank = match issuer.map(|i| i.step) {
                    Some(Step::Compiled(_)) => 0,
                    Some(Step::Notices) => 0,
                    Some(Step::Answer) => 1,
                    None => 2,
                    Some(_) => 1,
                };
                let key = (rank, statement.unwrap_or(usize::MAX));
                (
                    key,
                    Shown {
                        line: read_line(record, &head, self.style, self.timed),
                        head,
                        record,
                    },
                )
            })
            .collect();
        if self.style == Style::Snapshot {
            lines.sort_by(|a, b| (a.0, &a.1.line).cmp(&(b.0, &b.1.line)));
        }
        for (_, shown) in lines {
            let _ = writeln!(out, "%{} = {}", self.next, shown.line);
            self.printed.push((self.next, shown));
            self.next += 1;
        }
    }
}

impl Execution<'_> {
    /// The execution block, after the IR part `ir`: in the order the engine
    /// ran (the preparation; each tree's start; each tree's worklist; the
    /// final values; what was read after every statement), then the answer
    /// or the error, then the time.
    fn render(&self, out: &mut String, ir: &IrPart, style: Style) {
        let ctx = self.ctx;
        out.push_str("== execution ==\n");
        let _ = writeln!(
            out,
            "limits: read cap {}, probe cap {}, edge cap {}",
            ctx.eph.read_cap(),
            ctx.probe_cap,
            ctx.eph.edge_cap()
        );
        let budgets = &ctx.budgets;
        let _ = writeln!(
            out,
            "budgets: target walk {} references, extent walk {} rows, {} tests, {} deep",
            budgets.target_walk, budgets.extent_walk, budgets.tests, budgets.depth
        );

        let mut p = Printer {
            style,
            timed: self.elapsed.is_some(),
            next: ir.next_value(),
            number: ir.numbers(),
            probe_number: HashMap::new(),
            compiled_number: HashMap::new(),
            printed: Vec::new(),
        };
        let number = ir.numbers();
        let tree_of_key = |key: usize| number.get(&key).and_then(|v| ir.tree_of(*v));
        let activations = ctx.probes.activations();

        // Where each read stands.
        let shown: Vec<&SqlRecord> = self
            .records
            .iter()
            .filter(|r| {
                style == Style::Live || (r.path != SqlPath::LayerPopulate && !r.is_layer_touch())
            })
            .collect();
        let first_issued = shown
            .iter()
            .position(|r| r.issuer.is_some())
            .unwrap_or(shown.len());
        let slots: Vec<(Slot, &SqlRecord)> = shown
            .iter()
            .enumerate()
            .map(|(at, record)| {
                let slot = match record.issuer {
                    None if at < first_issued => Slot::Preparation,
                    None => Slot::After,
                    Some(Issuer {
                        statement: Some(key),
                        step,
                    }) => match (tree_of_key(key), step) {
                        (None, _) | (_, Step::Notices | Step::Answer) => Slot::After,
                        (Some(t), Step::Materialise) => Slot::Start(t, StartPart::Materialise),
                        (Some(t), Step::Probe(at)) => {
                            if activations.get(at).is_some_and(|a| a.round > 0) {
                                Slot::Start(t, StartPart::Refinement)
                            } else {
                                Slot::Start(t, StartPart::Probes)
                            }
                        }
                        (Some(t), Step::Count(_)) => Slot::Start(t, StartPart::Counts),
                        (Some(t), Step::Read) => Slot::Start(t, StartPart::Own),
                        (Some(t), Step::Compiled(_) | Step::CompiledRows(_)) => {
                            Slot::Worklist(t, WorklistPart::Compiled)
                        }
                        (Some(t), Step::Notify(_)) => {
                            Slot::Worklist(t, WorklistPart::Notifications)
                        }
                    },
                    Some(Issuer {
                        statement: None, ..
                    }) => Slot::After,
                };
                (slot, *record)
            })
            .collect();
        let in_slot = |slot: Slot| -> Vec<&SqlRecord> {
            slots
                .iter()
                .filter(|(s, _)| *s == slot)
                .map(|(_, r)| *r)
                .collect()
        };

        let preparation = in_slot(Slot::Preparation);
        if !preparation.is_empty() {
            out.push_str("\npreparation:\n");
            p.reads(out, preparation);
        }

        // The placement the engine made of each tree it placed, joined
        // (its reads numbered `Rk` across the trees).
        let placements = &ctx.compiled.placements;
        let placed = crate::plan::Placed::joined(&ir.ir, placements, ctx.budgets);
        let tops = ir.tops();

        // Each tree's start, in the order written.
        for (tree, top) in tops.iter().enumerate() {
            let mut block = String::new();
            let materialise = in_slot(Slot::Start(tree, StartPart::Materialise));
            if !materialise.is_empty() {
                block.push_str("materialise:\n");
                p.reads(&mut block, materialise);
            }
            for (round_zero, heading, part) in [
                (true, "probes:\n", StartPart::Probes),
                (false, "refinement:\n", StartPart::Refinement),
            ] {
                if !round_zero {
                    // The count reads and the placement come between wave
                    // 0 and the refinement.
                    let counts = in_slot(Slot::Start(tree, StartPart::Counts));
                    if !counts.is_empty() {
                        block.push_str("counts:\n");
                        p.reads(&mut block, counts);
                    }
                    if placements.iter().any(|(t, _)| *t == tree) {
                        let mut text = String::new();
                        placement(&mut text, &ir.ir, &placed, tree);
                        if !text.is_empty() {
                            block.push_str("placement:\n");
                            block.push_str(&text);
                        }
                    }
                }
                let reads = in_slot(Slot::Start(tree, part));
                let probes: Vec<(usize, &crate::execution_context::ProbeActivation)> = activations
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| {
                        (a.round == 0) == round_zero && tree_of_key(a.statement) == Some(tree)
                    })
                    .collect();
                if probes.is_empty() && reads.is_empty() {
                    continue;
                }
                block.push_str(heading);
                for (position, probe) in probes {
                    probe_line(
                        &mut block,
                        &mut p,
                        position,
                        probe,
                        activations,
                        ctx.probe_cap,
                    );
                    let of_probe: Vec<&SqlRecord> = reads
                        .iter()
                        .copied()
                        .filter(|r| r.issuer.map(|i| i.step) == Some(Step::Probe(position)))
                        .collect();
                    p.reads(&mut block, of_probe);
                }
                // Reads of a probe that never settled (the execution
                // failed first).
                let unsettled: Vec<&SqlRecord> = reads
                    .iter()
                    .copied()
                    .filter(|r| match r.issuer.map(|i| i.step) {
                        Some(Step::Probe(at)) => !p.probe_number.contains_key(&at),
                        _ => true,
                    })
                    .collect();
                p.reads(&mut block, unsettled);
            }
            let own = in_slot(Slot::Start(tree, StartPart::Own));
            if !own.is_empty() {
                block.push_str("own reads:\n");
                p.reads(&mut block, own);
            }
            if !block.is_empty() {
                let _ = write!(out, "\nstart of %{top}:\n{block}");
            }
        }

        // Each tree's worklist, in the order written.
        let facts = &ctx.compiled;
        for (tree, top) in tops.iter().enumerate() {
            let mut block = String::new();
            let compiled_reads = in_slot(Slot::Worklist(tree, WorklistPart::Compiled));
            let cores: Vec<&crate::statement::compiled::CompiledCore> =
                facts.cores.iter().filter(|c| c.tree == tree).collect();
            let fallbacks: Vec<_> = facts.fallbacks.iter().filter(|f| f.tree == tree).collect();
            if !cores.is_empty() || !fallbacks.is_empty() || !compiled_reads.is_empty() {
                block.push_str("compiled:\n");
                for core in cores {
                    compiled_core(&mut block, &mut p, core);
                    let of_core: Vec<&SqlRecord> = compiled_reads
                        .iter()
                        .copied()
                        .filter(|r| match r.issuer.map(|i| i.step) {
                            Some(Step::Compiled(k) | Step::CompiledRows(k)) => k == core.read,
                            _ => false,
                        })
                        .collect();
                    p.reads(&mut block, of_core);
                }
                for fallback in fallbacks {
                    let _ = writeln!(
                        block,
                        "core {}: answered by the worklist: {}",
                        numbered(&fallback.statements),
                        fallback.why
                    );
                }
                // Reads of a compiled read the facts do not hold (the
                // execution failed before they were kept).
                let unkept: Vec<&SqlRecord> = compiled_reads
                    .iter()
                    .copied()
                    .filter(|r| match r.issuer.map(|i| i.step) {
                        Some(Step::Compiled(k) | Step::CompiledRows(k)) => {
                            !p.compiled_number.contains_key(&k)
                        }
                        _ => true,
                    })
                    .collect();
                p.reads(&mut block, unkept);
            }
            let notified = in_slot(Slot::Worklist(tree, WorklistPart::Notifications));
            if !notified.is_empty() {
                block.push_str("notifications:\n");
                p.reads(&mut block, notified);
            }
            if !block.is_empty() {
                let _ = write!(out, "\nworklist of %{top}:\n{block}");
            }
        }

        // Each statement's final value; a statement the run never reached
        // (it failed first) has none and is not listed.
        let mut results = String::new();
        for (i, statement) in ir.statements.iter().enumerate() {
            if statement.is_context_line() || !statement.is_computed(ctx) {
                continue;
            }
            let Some(selection) = statement.get_selection(ctx) else {
                continue;
            };
            let symbols: BTreeSet<i64> = selection.nodes.iter().map(|n| n.symbol.id).collect();
            let (cut, len) = match selection.instance_ids() {
                Operand::Whole(ids) => (false, ids.len()),
                Operand::Cut(ids) => (true, ids.len()),
            };
            let _ = writeln!(
                results,
                "%{} : {} ({})",
                i + 1,
                set_value("Instance", cut, len),
                plural(symbols.len(), "symbol", "symbols")
            );
        }
        if !results.is_empty() {
            let _ = write!(out, "\nresults:\n{results}");
        }

        let after = in_slot(Slot::After);
        if !after.is_empty() {
            out.push_str("\nafter the statements:\n");
            p.reads(out, after);
        }

        match self.outcome {
            Ok(res) => answer(out, res),
            Err(message) => error(out, message),
        }
        if let Some(elapsed) = self.elapsed {
            timing(out, elapsed, p.printed);
        }
    }
}

/// One probe as a value: the statement probed, its attempt, its round, how
/// it was asked and its outcome.
fn probe_line(
    out: &mut String,
    p: &mut Printer,
    position: usize,
    probe: &crate::execution_context::ProbeActivation,
    activations: &[crate::execution_context::ProbeActivation],
    probe_cap: usize,
) {
    let attempt = activations[..=position]
        .iter()
        .filter(|a| a.statement == probe.statement)
        .count();
    let neighbour = |n: &BoundNeighbour| {
        format!(
            "{} ({})",
            p.name(n.statement),
            plural(n.rows, "instance", "instances")
        )
    };
    let asked = match &probe.asked {
        Asked::Alone => "own words".to_string(),
        Asked::Role {
            neighbour: n,
            kinds,
        } => {
            let kinds: Vec<&str> = kinds
                .iter()
                .map(|k| match k {
                    RoleKind::References => "refs",
                    RoleKind::Containment => "has",
                })
                .collect();
            format!("role {} through {}", neighbour(n), kinds.join(", "))
        }
        Asked::Walk { driver, tested } => {
            let tested: Vec<String> = tested.iter().map(neighbour).collect();
            format!("walk {}, test {}", neighbour(driver), tested.join(", "))
        }
    };
    let outcome = match probe.resolved {
        Some(n) => format!("resolved : {}", set_value("Instance", false, n)),
        None => format!("capped at {probe_cap} : Set<Instance, cut>"),
    };
    let _ = writeln!(
        out,
        "%{} = probe of {}, attempt {attempt}, round {}: {asked} -> {outcome}",
        p.next,
        p.name(probe.statement),
        probe.round
    );
    p.probe_number.insert(position, p.next);
    p.next += 1;
}

/// One compiled core: its statements and root, the compiled read as a
/// value, and what it kept of each statement.
fn compiled_core(
    out: &mut String,
    p: &mut Printer,
    core: &crate::statement::compiled::CompiledCore,
) {
    let _ = writeln!(
        out,
        "core {}; read from root %{}",
        numbered(&core.statements),
        core.root
    );
    p.compiled_number.insert(core.read, p.next);
    let _ = writeln!(
        out,
        "%{} = compiled read of the core from %{}: walked outward keeping pairs, survivors \
         kept inward, each statement read back out from what its neighbour kept",
        p.next, core.root
    );
    for one in &core.kept {
        let from = match (one.from, one.along, one.given) {
            (Some(from), Some(along), false) if one.tested.is_some() => {
                let bounds = one.tested.expect("guarded");
                format!(
                    "tested per row of %{from} along %{along}, not walked: at most {} rows \
                     per row and arm, then, for the rows left undecided, what the \
                     decided rows did not read of {} per arm; read out from what was kept of %{from} to the read cap",
                    bounds.per_row, bounds.total
                )
            }
            (Some(from), Some(along), false) => {
                format!("walked along %{along}, read back out from what was kept of %{from}")
            }
            (Some(from), Some(along), true) => format!(
                "its ids read whole, tested along %{along} both ways, read back out \
                 against what was kept of %{from}"
            ),
            (_, _, false) => "its own rows".to_string(),
            (_, _, true) => "its ids read whole".to_string(),
        };
        let _ = writeln!(
            out,
            "{INDENT}%{}: {from} : kept {}{}",
            one.statement,
            set_value("Instance", one.lower_bound, one.rows),
            if one.lower_bound {
                ", a lower bound"
            } else {
                ""
            }
        );
    }
    // The line an empty core's facts name (unit A5c).
    if let Some(e) = core.emptied {
        let _ = writeln!(
            out,
            "{INDENT}emptied along %{}: said on %{}, naming %{}",
            e.along, e.receiver, e.neighbour
        );
    }
    p.next += 1;
}

/// The placement the engine made of tree `tree` (by position), from
/// `placed`, the placements of every tree placed, joined: each core's root
/// and why (its membership is the IR's), the reads in the order they can
/// run, what was placed nowhere and the stops.
fn placement(out: &mut String, ir: &Ir, placed: &crate::plan::Placed, tree: usize) {
    use crate::plan::place::{Driver, Placement, ReadMode, RootWhy, Stage, WalkKind};

    for core in placed.cores.iter().filter(|c| c.tree == tree) {
        let root = match (core.root, core.why) {
            (Some(r), RootWhy::SmallestWhole(n)) => {
                format!("root %{r}, the smallest whole statement ({n})")
            }
            (Some(r), RootWhy::Counted { own, fits, largest }) => {
                let largest = largest.map_or(String::new(), |(count, budget)| {
                    format!("; its largest walk counted {} of {budget}", count.text())
                });
                if fits {
                    format!(
                        "root %{r}, the smallest whole statement whose walks fit their \
                         budgets ({own}{largest})"
                    )
                } else {
                    format!(
                        "root %{r}, the smallest whole statement ({own}); no candidate's \
                         walks fit their budgets{largest}"
                    )
                }
            }
            (
                Some(r),
                RootWhy::SmallerWalks {
                    own,
                    largest,
                    over,
                    over_largest,
                },
            ) => {
                let walk = |largest: Option<(crate::plan::Count, u64)>| {
                    largest.map_or("nothing".to_string(), |(count, budget)| {
                        format!("{} of {budget}", count.text())
                    })
                };
                format!(
                    "root %{r}, whose walks fit their budgets and whose largest takes less \
                     than 1/{} of the share of its budget that %{over}'s takes ({own}; its \
                     largest walk counted {}, %{over}'s {})",
                    crate::plan::place::SMALLER_BY,
                    walk(largest),
                    walk(over_largest)
                )
            }
            (Some(r), RootWhy::NoneWhole(Some(count))) => format!(
                "root %{r}, none whole: the smallest that names a start ({})",
                count.text()
            ),
            (Some(r), RootWhy::NoneWhole(None)) => {
                format!("root %{r}, none whole or counted: the first that names a start")
            }
            _ => "no root: nothing names a start".to_string(),
        };
        let _ = writeln!(out, "core {}; {root}", numbered(&core.statements));
    }
    for (at, read) in placed.reads.iter().enumerate() {
        if ir.tree_of(read.of) != Some(tree) {
            continue;
        }
        let driver = match &read.driver {
            Driver::Own => "its own words".to_string(),
            Driver::Given(p) => format!("the value of %{p}, read whole"),
            Driver::Materialised => "its layer".to_string(),
            Driver::Operands(o) if o.len() == 1 => format!("the ids of %{}", o[0]),
            Driver::Operands(o) => format!("the union of {}", numbered(o)),
            Driver::Walk { from, arms } => {
                let arms: Vec<String> = arms
                    .iter()
                    .map(|a| {
                        format!(
                            "{} {} walk, {} {}s{}{}",
                            match a.walk.arm {
                                crate::plan::Arm::References => "refs",
                                crate::plan::Arm::Containment => "has",
                            },
                            match a.kind {
                                WalkKind::Target => "target",
                                WalkKind::Extent => "extent",
                            },
                            a.budget,
                            a.rows.word().to_lowercase(),
                            if a.fenced { ", fenced" } else { "" },
                            a.count
                                .map_or(String::new(), |c| format!(", counted {}", c.text()))
                        )
                    })
                    .collect();
                format!("walk from %{from} ({})", arms.join("; "))
            }
            Driver::Kept(p) => format!("what was kept of %{p}"),
        };
        let stage = match read.stage {
            Stage::Operand => " before its statement",
            Stage::Core => "",
            Stage::Optional => " after the core",
        };
        let mode = match read.mode {
            ReadMode::Whole => "whole",
            ReadMode::Cut => "cut, a lower bound",
            ReadMode::AtRunTime => "decided when read",
        };
        let _ = writeln!(
            out,
            "R{} = read of %{}{stage}: {driver} : {mode}",
            at + 1,
            read.of
        );
        for (value, depth) in &read.tests {
            let _ = writeln!(out, "{INDENT}test %{value}, depth {depth}");
        }
        for bound in &read.bound {
            let _ = writeln!(
                out,
                "{INDENT}ids of %{}{}",
                bound.value,
                if bound.fenced { ", fenced" } else { "" }
            );
        }
    }
    // What was placed nowhere (a core that stopped).
    let unplaced: Vec<usize> = ir
        .instructions()
        .iter()
        .map(|i| i.value)
        .filter(|v| ir.tree_of(*v) == Some(tree))
        .filter(|v| !placed.placement.contains_key(v))
        .collect();
    if !unplaced.is_empty() {
        let _ = writeln!(out, "not placed: {}", numbered(&unplaced));
    }
    debug_assert!(placed
        .placement
        .values()
        .all(|p| matches!(p, Placement::Read(r) | Placement::Fused { read: r, .. } if *r < placed.reads.len())));
    for stop in placed
        .stops
        .iter()
        .filter(|s| ir.tree_of(s.statement()) == Some(tree))
    {
        let _ = writeln!(out, "stop: {}", stop.sentence(ir, placed));
    }
}

/// The first line of every explanation.
const HEADER: &str = "askl explain\n";

/// The error section; a blank line before it unless it is all there is.
fn error(out: &mut String, message: &str) {
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str("error:\n");
    for text in message.lines() {
        let _ = writeln!(out, "{}", format!("{INDENT}{text}").trim_end());
    }
}

/// A statement as printed: its line, who it was for, and its record.
struct Shown<'r> {
    line: String,
    head: String,
    record: &'r SqlRecord,
}

/// How many of the slowest statements the timed explanation lists.
const SLOWEST: usize = 5;

/// A time in microseconds, as the explanation prints it: milliseconds to
/// the microsecond.
fn millis(us: u64) -> String {
    format!("{}.{:03} ms", us / 1000, us % 1000)
}

/// The timed explanation's tail: the request's wall time, what the
/// statements printed took in all, and the slowest of them by time (ties by
/// number), each with its value number, who it was for and its shape.
fn timing(out: &mut String, elapsed: std::time::Duration, printed: Vec<(usize, Shown)>) {
    let wall = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
    let summed: u64 = printed.iter().filter_map(|(_, s)| s.record.took_us).sum();
    let unfinished = printed
        .iter()
        .filter(|(_, s)| s.record.took_us.is_none())
        .count();
    out.push_str("\ntime:\n");
    let _ = writeln!(
        out,
        "{INDENT}request {}; {} took {} in all (they may overlap){}",
        millis(wall),
        plural(printed.len(), "statement", "statements"),
        millis(summed),
        if unfinished > 0 {
            format!(", {unfinished} never finished")
        } else {
            String::new()
        }
    );
    let mut slowest: Vec<&(usize, Shown)> = printed
        .iter()
        .filter(|(_, s)| s.record.took_us.is_some())
        .collect();
    slowest.sort_by_key(|(n, s)| (std::cmp::Reverse(s.record.took_us), *n));
    if slowest.is_empty() {
        return;
    }
    out.push_str("slowest:\n");
    for (n, shown) in slowest.into_iter().take(SLOWEST) {
        let head = if shown.head.is_empty() {
            "for no statement".to_string()
        } else {
            shown.head.clone()
        };
        let _ = writeln!(
            out,
            "{INDENT}%{n} {} {head}: {}{} #{}",
            millis(shown.record.took_us.unwrap_or(0)),
            shown.record.path.word(),
            shown
                .record
                .cache
                .map_or(String::new(), |c| format!(" {}", c.branch.word())),
            shown.record.shape()
        );
    }
}

/// One SQL statement as a value, after its `%n = `; with `timed`, how long
/// it took at the end.
fn read_line(record: &SqlRecord, head: &str, style: Style, timed: bool) -> String {
    let mut line = String::from(match record.path {
        SqlPath::LayerPopulate => "populate",
        _ => "read",
    });
    if !head.is_empty() {
        let _ = write!(line, " {head}");
    }
    let _ = write!(line, ": {}", record.path.word());
    if let Some(cache) = record.cache {
        let _ = write!(line, " {}", cache.branch.word());
        if style == Style::Live {
            let _ = write!(line, " {}", cache.outcome.word());
        }
    }
    let _ = write!(line, " #{}", record.shape());
    match record.limit {
        None => line.push_str(" no limit"),
        Some(limit) => {
            let _ = write!(line, " limit {}", limit.limit.get());
            match limit.rows {
                None => line.push_str(" rows ?"),
                Some(rows) => {
                    let mode = match record.cut() {
                        Some(cut) => format!("cut {}", cut.word()),
                        None => "whole".to_string(),
                    };
                    let _ = write!(line, " rows {rows} : {mode}");
                }
            }
        }
    }
    if timed {
        match record.took_us {
            Some(us) => {
                let _ = write!(line, ", {}", millis(us));
            }
            None => line.push_str(", ? ms"),
        }
    }
    line
}

/// The answer's size and its warnings.
fn answer(out: &mut String, res: &ExecutionResult) {
    let symbols: BTreeSet<i64> = res.nodes.0.iter().map(|n| n.symbol.id).collect();
    let pairs: BTreeSet<(i64, i64)> = res
        .edges
        .0
        .iter()
        .map(|(from, to, _)| (from.symbol_id.0, to.symbol_id.0))
        .collect();
    out.push_str("\nanswer:\n");
    let _ = writeln!(
        out,
        "{INDENT}{} of {}, {} drawn as {}, {}",
        plural(res.nodes.0.len(), "instance", "instances"),
        plural(symbols.len(), "symbol", "symbols"),
        plural(res.edges.0.len(), "reference", "references"),
        plural(pairs.len(), "edge", "edges"),
        plural(
            res.has_edges.0.len(),
            "containment edge",
            "containment edges"
        ),
    );
    if !res.edges_truncated.is_empty() {
        let _ = writeln!(
            out,
            "{INDENT}{} more out-edges than the edge cap",
            plural(res.edges_truncated.len(), "symbol has", "symbols have")
        );
    }
    out.push_str("warnings:\n");
    if res.warnings.is_empty() {
        let _ = writeln!(out, "{INDENT}none");
    }
    for w in &res.warnings {
        let _ = writeln!(
            out,
            "{INDENT}{:?} line {} `{}`: {}",
            w.kind,
            line(&w.span),
            w.span.as_str().trim(),
            w.message
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use index::db_diesel::sql_trace::{
        CacheBranch, CacheOutcome, CacheUse, ReadLimit, TracedLimit,
    };

    fn record(cache: Option<CacheUse>, limit: Option<(i64, Option<usize>)>) -> SqlRecord {
        SqlRecord {
            path: if cache.is_some() {
                SqlPath::CachedRead
            } else {
                SqlPath::DirectLoad
            },
            cache,
            sql: "SELECT a FROM t LIMIT $1".to_string(),
            binds: Vec::new(),
            rendered: String::new(),
            limit: limit.map(|(limit, rows)| TracedLimit {
                limit: ReadLimit::rows(limit),
                ordered: false,
                rows,
            }),
            issuer: None,
            took_us: None,
        }
    }

    /// Timed, a read says how long it took, in milliseconds to the
    /// microsecond; one whose future never finished says `?`.
    #[test]
    fn a_timed_read_says_how_long_it_took() {
        let shape = record(None, None).shape();
        let took = SqlRecord {
            took_us: Some(291_402),
            ..record(None, Some((6, Some(2))))
        };
        assert_eq!(
            read_line(&took, "for %2, own read", Style::Snapshot, true),
            format!(
                "read for %2, own read: direct_load #{shape} limit 6 rows 2 : whole, 291.402 ms"
            )
        );
        assert_eq!(
            read_line(&record(None, None), "", Style::Live, true),
            format!("read: direct_load #{shape} no limit, ? ms")
        );
        assert_eq!(
            read_line(&took, "", Style::Live, false),
            format!("read: direct_load #{shape} limit 6 rows 2 : whole")
        );
    }

    /// A read says its path, branch, shape, limit, rows and mode; whether
    /// the cache answered it only live.
    #[test]
    fn a_read_says_its_path_shape_limit_rows_and_mode() {
        let cached = Some(CacheUse {
            branch: CacheBranch::Persistent,
            outcome: CacheOutcome::Hit,
        });
        let shape = record(None, None).shape();
        assert_eq!(shape.len(), index::db_diesel::sql_trace::SHAPE_HASH_LEN);
        assert_eq!(
            read_line(&record(cached, Some((6, Some(6)))), "for %2, own read", Style::Live, false),
            format!(
                "read for %2, own read: cached_read persistent hit #{shape} limit 6 rows 6 : cut unordered"
            )
        );
        assert_eq!(
            read_line(
                &record(cached, Some((6, Some(2)))),
                "",
                Style::Snapshot,
                false
            ),
            format!("read: cached_read persistent #{shape} limit 6 rows 2 : whole")
        );
        assert_eq!(
            read_line(&record(None, Some((6, None))), "", Style::Live, false),
            format!("read: direct_load #{shape} limit 6 rows ?")
        );
        assert_eq!(
            read_line(&record(None, None), "for the answer", Style::Live, false),
            format!("read for the answer: direct_load #{shape} no limit")
        );
    }
}
