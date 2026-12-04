//! `askl explain`: what the engine decided for one query and what it read,
//! printed as numbered values.
//!
//! The explanation is rendered from what the execution left behind and
//! nothing else: the statement tree with each statement's command, block
//! record ([`crate::statement::BlockContext`]) and role, the request's probe facts
//! ([`crate::statement::probe::ProbeFacts`]), each statement's final
//! selection, the SQL trace of the request (every statement it issued, with
//! who it was issued for: [`index::db_diesel::sql_trace::Issuer`]) and the
//! answer.  It computes nothing the engine did not.  The server answers
//! `POST /query?format=explain` with it (`text/plain`); the tests keep
//! snapshots of it ([`Style::Snapshot`]).
//!
//! The values are the plan's and the executor's.  The statements are the
//! statement instructions of the plan's IR ([`crate::plan`], unit A3); the
//! IR's other instructions, the conditions (the lines of a core) and the
//! operands (the sources of a statement), follow them, and then WHERE SQL
//! ENDS: the placement the engine made of each tree with
//! [`crate::plan::place_reads`], right after the tree's wave 0 and count
//! reads, as it kept it
//! ([`crate::statement::compiled::CompiledFacts::placements`]); the
//! explanation does not place again.  A tree the engine did not place
//! prints none: the execution failed before it, or the compiled core is
//! switched off (`ASKL_COMPILE_CORE=off` until unit A7), which places
//! nothing.  The placed plan is not all the execution did: a core the
//! compiled core took (the default since unit A6) is printed under
//! `compiled:`, a core it left to the worklist (or every core, with the
//! switch off) is answered by the worklist, and the probes and reads that
//! follow are what was done.  A value is written `%n = …`; values are
//! numbered in the order they are printed, statements first, so a probe or a
//! read can name the statement it was for, and a probe the neighbours it was
//! bound by, by number.
//!
//! ## The format
//!
//! ```text
//! askl explain
//! limits: read cap 5, probe cap 5, edge cap 0
//! budgets: target walk 30000 references, extent walk 500000 rows, 16 tests, 8 deep
//! query:
//!    1 | mod("modx") { some { "lock" } }
//!
//! statements:
//! %1 = statement `mod("modx") { … }` line 1 : Set<Instance, whole> 1 (1 symbol)
//!      in       top level
//!      role     required: names a start
//!      own      mod("modx")
//!      relates  nothing (top level)
//!      context  nothing carried
//! %2 = statement `some { … }` line 1 : Set<Instance, whole> 1 (1 symbol)
//!      in       %1
//!      some     required, whatever it names
//!      role     required: some
//!      own      nothing
//!      relates  has or refs (bare)
//!      context  nothing carried
//! %3 = statement `"lock"` line 1 : Set<Instance, whole> 1 (1 symbol)
//!      …
//!
//! plan:
//! %4 = condition %2 in %1: has or refs : Set<Instance, unread>, visits Reference, Instance
//! %5 = condition %3 in %2: has or refs : Set<Instance, unread>, visits Reference, Instance
//!
//! where SQL ends:
//! core %1 %2 %3, lines %4 %5; root %1, the smallest whole statement (1)
//! R1 = read of %1: its own words : whole
//! R2 = read of %3: its own words : whole
//! R3 = read of %4: walk from %1 (refs extent walk, 500000 references; has extent walk, 500000 instances) : decided when read
//!      test %2, depth 1
//!      test %5, depth 2
//!      ids of %3, fenced
//!
//! probes:
//! %6 = probe of %1, attempt 1, round 0: own words -> resolved : Set<Instance, whole> 1
//! %7 = probe of %3, attempt 1, round 0: own words -> resolved : Set<Instance, whole> 1
//! %8 = probe of %2, attempt 1, round 1: role %1 (1 instance) through refs, has -> capped at 5 : Set<Instance, cut>
//! %9 = probe of %2, attempt 2, round 2: walk %1 (1 instance), test %3 (1 instance) -> resolved : Set<Instance, whole> 1
//!
//! reads:
//! %10 = read for %1, probe %6: cached_read plain #dca488b56bf01fed limit 6 rows 1 : whole
//! %11 = read for %1, own read: cached_read persistent #17adc25f033687c1 limit 6 rows 0 : whole
//! %14 = read for %2, probe %8: cached_read plain #bd7c0d0565be52bc limit 6 rows 1 : whole
//! %17 = read for %2, notified by %1: cached_read persistent #17adc25f033687c1 limit 6 rows 1 : whole
//! …
//!
//! not for one statement:
//! %29 = read for the answer: cached_read persistent #1dd4e09a966a2651 no limit
//! %31 = read: cached_read plain #bfc7f4e051b644ca no limit
//!
//! answer:
//!      3 instances of 3 symbols, 2 references drawn as 2 edges, 1 containment edge
//! warnings:
//!      none
//! ```
//!
//! Timed (what the server answers: [`Explanation::elapsed`] is given), each
//! read ends with how long it took, and the explanation with the request's
//! time and its slowest reads:
//!
//! ```text
//! %9 = read for %1, probe %4: cached_read plain miss #b923c5f730feb3b9 limit 6 rows 1 : whole, 0.412 ms
//! …
//! warnings:
//!      none
//!
//! time:
//!      request 880.412 ms; 82 statements took 2605.336 ms in all (they may overlap)
//! slowest:
//!      %31 291.402 ms for %3, own read: cached_read plain #60d5b6099201ae33
//!      …
//! ```
//!
//! Line by line:
//!
//! - `limits:` the request's read cap (a read cut at it is `cut`), probe cap
//!   (a probe resolves at most this many instances) and per-node edge cap
//!   (`0`: none).
//! - `budgets:` the budgets the plan is placed under
//!   ([`crate::plan::Budgets`]): a walk from a target in references, an
//!   extent walk in rows, K tests and D levels in one read.
//! - `query:` the query with its line numbers; every `line N` below is one
//!   of these.
//! - **A statement** (`%n = statement …`), every statement of the query in
//!   pre-order (a statement, then the statements of its braces): its own
//!   words (`{ … }` stands for its braces) and the line they start on; its
//!   value, the instances it selected in the end, as `Set<Instance, whole>`
//!   or `Set<Instance, cut>` (a limit cut something out of it) with the
//!   count, or `no selection`.  Then its record: `in` the statement whose
//!   braces hold it (or `top level`); `quiet` when the statement is
//!   written with `quiet`, computed and not drawn, its braces neither
//!   (decision 23); `drawn` for a statement written with `forced`; `some`
//!   for a statement written with `some`; `role` required or optional
//!   (a statement is required when it names a start, is written with
//!   `some`, or lies between two that do; the required statements of a
//!   top-level statement are its core; every other statement is optional),
//!   and for a required one which part of the rule made it so (`names a
//!   start`, `some`, `between two that start`; decision 7); `own`
//!   the terms it wrote itself; `relates` its relationship to the statement
//!   it is in: the words that asked for it with their line, and `carried`
//!   when it reaches the braces below too, or `bare` with the edge read
//!   when no word was written; `context` the record of its block, what the
//!   `context` lines of the blocks around it hold for it: the settings in
//!   force by kind (`project`, `type`, `package`, `relationship`; a
//!   setting cancelled by `any(kind)` is the setting of its kind), then the
//!   hidden list and what is shown again, outside in (`hidden: hide(…)`,
//!   `shown again: unhide(…)` or `shown again: unhide`), the limits and a
//!   nesting marker, one per line as `line N  kind: term`, or `nothing
//!   carried`.
//! - `plan:` the IR's conditions (`%n = condition %c in %p: <edge> :
//!   Set<Instance, unread>, visits …`: the line by which `%c` is reached
//!   from `%p`, as a read of its own, and the row types that read visits)
//!   and operands (`%n = operand of %s: `#x`, the value of %d :
//!   Set<Symbol, unread>`; a source that is not a label is `materialised
//!   into a layer`, `all` is `every row`).  Printed only when there is one.
//! - `where SQL ends:` the placed plan.  One line per core: its statements,
//!   its lines and its root with the reason (`the smallest whole statement
//!   (N)`, or with none whole the smallest that names a start, or the first
//!   when nothing was counted).  Then the reads, in the order they can run,
//!   `Rk = read of %v[ before its statement| after the core]: <driver> :
//!   <mode>`: the driver is `its own words`, `the ids of %o` / `the union
//!   of %o %p` (its operands), `the value of %d, read whole` (a label's),
//!   `its layer`, `walk from %x (<arm>; …)` with each arm's relation, kind
//!   (`target` or `extent`), budget in the rows it visits, `fenced`, and
//!   its count when one was made, or `what was kept of %p` (an optional
//!   statement); the mode is `whole`, `cut, a lower bound` or `decided
//!   when read` (not counted to its budget).  Under a read: `test %v, depth
//!   d` for each instruction fused into it, `ids of %v[, fenced]` for each
//!   whole value bound into it that does not drive it.  Then `not placed:`
//!   (what a core that stopped left) and `stop:` with each stop's sentence.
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
//!   layers), `probe %p`, `own read` (phase R), `compiled read %c` (the
//!   read of a compiled core, issued for its root), `rows of compiled read
//!   %c` (what that read kept of the statement, read back with its
//!   families) or `notified by %m` (a
//!   notification from `%m` changing its selection); then the path
//!   (`cached_read`, `direct_load`, `fetch_more`, `layer_populate`: a
//!   statement of a layer's populate transaction is a `populate` value, not
//!   a `read`), the cache branch of a cached read, whether the
//!   result cache answered it (`hit` / `miss`; live only), the shape (`#`
//!   and the first 16 hex digits of the SHA-256 of its text, as the golden
//!   files and `perf/` name it), and, for a read whose rows the engine
//!   compares with a limit, `limit L rows R` and its mode: `whole`, or `cut
//!   unordered` / `cut ordered` when it returned as many rows as its limit
//!   (N8's marks).  `no limit` for the others: they return what they ask
//!   for, and some are existence checks.
//! - `not for one statement:` the reads issued for no single statement:
//!   `for the notices` (the warnings and notices said once every statement
//!   ran), `for the answer` (the edges and the containment drawn between
//!   the answer's rows), and those issued outside every statement's work
//!   (the root layers), which say nothing.  A notification's reads are for
//!   the statement whose selection it changes.
//! - `answer:` the engine's answer, before the request's per-statement
//!   symbol cap and listing cap are applied (they are applied when the
//!   response is assembled, which `format=explain` does not do), and
//!   `warnings:` its warnings in the order they are shown, each with its
//!   kind, line and words.  A query that failed while executing ends with
//!   `error:` and the message instead; what ran before the failure is
//!   printed above it.
//! - Timed only: `, T ms` at the end of each read, how long the engine
//!   waited for that statement ([`SqlRecord::took_us`], milliseconds to the
//!   microsecond; a cache hit is near zero; `? ms` for one whose future never
//!   finished); then `time:`, the request's wall time (the preparation and
//!   the run, as the server measured them), how many statements are printed
//!   and what they took summed (statements of one request run concurrently,
//!   so the sum is more than the wall time when they overlap, and `N never
//!   finished` when some did not), and `slowest:`, the five statements that
//!   took longest (ties by number), each as its value number, its time, who
//!   it was for (as its line says, `for no statement` for one outside every
//!   statement's work), its path, its cache branch and its shape: the
//!   statement to look at first, found by one request.
//!
//! ## In part
//!
//! [`Sections::Plan`] (`sections=plan`) prints the plan only: `statements:`,
//! `plan:`, `where SQL ends:` and `compiled:`, each as the whole
//! explanation prints it and absent where the whole has none, then, for a
//! query that failed, its `error:`; a query that could not be run is its
//! `error:` alone.  The first line, `limits:`, `budgets:` and `query:` are
//! left out (the plan names the query's lines by number, and an error
//! quotes its line), and so is what the run did after the plan: the probes,
//! the reads, the answer, the warnings and the time.
//!
//! ## Snapshots
//!
//! [`Style::Snapshot`] prints what is the same from run to run on a shared
//! test database, as the golden files do: whether the result cache answered
//! a read is left out (the cache's history decides it), so are the
//! statements of a layer's populate transaction and the LRU touch of the
//! layers found (they run only for the first query that needs the layer),
//! and the reads of one value's step are sorted by their line (statements
//! of joined futures are issued in the order their connections come).
//! Nothing ephemeral is printed in either style: no ids, no binds.  Times
//! are printed only when the caller gives the request's wall time
//! ([`Explanation::elapsed`]; the server always does): the snapshots give
//! none, except the one that holds the timed format, which gives a fixed
//! wall time and fixed per-statement times in place of the measured ones.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::rc::Rc;

use index::db_diesel::sql_trace::{Issuer, SqlPath, SqlRecord, Step};
use index::db_diesel::Operand;
use index::edge::Edge;

use crate::execution_context::{statement_key, Asked, BoundNeighbour, ExecutionContext, RoleKind};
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

/// Which sections are printed (`sections=` on `/query?format=explain`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sections {
    /// The plan only: `statements:`, `plan:`, `where SQL ends:` and
    /// `compiled:`, each as the whole explanation prints it, and for a query
    /// that failed or was refused its `error:`.  Not the first line, the
    /// limits, the budgets or the query (the plan names its lines by
    /// number), nor what the run did (probes, reads), the answer, its
    /// warnings or the time.
    Plan,
    /// Everything (the default).
    All,
}

impl Sections {
    /// The value of `sections=`: absent is [`Sections::All`].
    pub fn from_name(name: Option<&str>) -> Result<Sections, String> {
        match name {
            None | Some("all") => Ok(Sections::All),
            Some("plan") => Ok(Sections::Plan),
            Some(other) => Err(format!(
                "unknown sections '{other}'; expected 'plan' or 'all'"
            )),
        }
    }
}

/// One query's execution, as the explanation reads it.
pub struct Explanation<'a> {
    pub query: &'a str,
    /// The parsed query: its root statement.
    pub root: &'a Rc<Statement>,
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

/// A set value: its row type, its mode and its size.
fn set_value(row: &str, cut: bool, len: usize) -> String {
    let mode = if cut { "cut" } else { "whole" };
    format!("Set<{row}, {mode}> {len}")
}

impl Explanation<'_> {
    /// The explanation, as text: every section.
    pub fn render(&self, style: Style) -> String {
        self.render_in(style, Sections::All)
    }

    /// The explanation, as text: the sections asked for.
    pub fn render_in(&self, style: Style, sections: Sections) -> String {
        let mut statements: Vec<Rc<Statement>> = Vec::new();
        let _ = crate::scope::visit::<_, ()>(self.root.scope(), &mut |s| {
            statements.push(s);
            Ok(true)
        });
        let number: HashMap<usize, usize> = statements
            .iter()
            .enumerate()
            .map(|(i, s)| (statement_key(s), i + 1))
            .collect();
        let name = |key: usize| match number.get(&key) {
            Some(n) => format!("%{n}"),
            None => "%?".to_string(),
        };
        let mut next = statements.len() + 1;

        let mut out = String::new();
        if sections == Sections::All {
            self.preamble(&mut out);
            out.push('\n');
        }
        out.push_str("statements:\n");
        for (i, statement) in statements.iter().enumerate() {
            self.statement(&mut out, i + 1, statement, &name);
        }

        // The plan: the IR's conditions and operands (its statements are
        // the values above), then where SQL ends.
        // Where SQL ends is the placement the engine made of each tree it
        // placed, as it made it; a tree it did not place prints none.
        let (ir, _) = crate::plan::build::of_statements(&statements, self.root);
        let placements = &self.ctx.compiled.placements;
        let placed = crate::plan::Placed::joined(&ir, placements, self.ctx.budgets);
        let trees: Vec<usize> = placements.iter().map(|(tree, _)| *tree).collect();
        plan(&mut out, &ir, &placed, &trees);
        next = ir
            .instructions()
            .last()
            .map_or(next, |i| next.max(i.value + 1));

        // What the compiled cores read (unit A4's switch; nothing with it
        // off): each compiled read a value, numbered on from the plan.
        let compiled_number = compiled(&mut out, &self.ctx.compiled, &mut next);

        // The plan sections end here; a query that failed says so.
        if sections == Sections::Plan {
            if let Err(message) = self.outcome {
                error(&mut out, message);
            }
            return out;
        }

        // Probes, in the order they were settled.
        let mut probe_number: HashMap<usize, usize> = HashMap::new();
        let activations = self.ctx.probes.activations();
        if !activations.is_empty() {
            out.push_str("\nprobes:\n");
        }
        let mut attempts: HashMap<usize, usize> = HashMap::new();
        for (position, probe) in activations.iter().enumerate() {
            probe_number.insert(position, next);
            let attempt = attempts.entry(probe.statement).or_default();
            *attempt += 1;
            let neighbour = |n: &BoundNeighbour| {
                format!(
                    "{} ({})",
                    name(n.statement),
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
                None => format!("capped at {} : Set<Instance, cut>", self.ctx.probe_cap),
            };
            let _ = writeln!(
                out,
                "%{next} = probe of {}, attempt {attempt}, round {}: {asked} -> {outcome}",
                name(probe.statement),
                probe.round
            );
            next += 1;
        }

        // Reads: those of one statement under it, in statement order, step
        // by step; the others after them.
        let shown: Vec<&SqlRecord> = self
            .records
            .iter()
            .filter(|r| {
                style == Style::Live || (r.path != SqlPath::LayerPopulate && !r.is_layer_touch())
            })
            .collect();
        let step_rank = |step: Step| -> (usize, usize) {
            match step {
                Step::Materialise => (0, 0),
                Step::Probe(p) => (1, p),
                Step::Read => (2, 0),
                Step::Count(k) => (2, 1 + k),
                Step::Compiled(k) => (3, 2 * k),
                Step::CompiledRows(k) => (3, 2 * k + 1),
                Step::Notify(from) => (4, number.get(&from).copied().unwrap_or(usize::MAX)),
                Step::Notices => (5, 0),
                Step::Answer => (6, 0),
            }
        };
        let step_words = |step: Step| -> String {
            match step {
                Step::Materialise => "materialise".to_string(),
                Step::Probe(p) => match probe_number.get(&p) {
                    Some(n) => format!("probe %{n}"),
                    None => "probe %?".to_string(),
                },
                Step::Read => "own read".to_string(),
                Step::Count(_) => "count of a walk".to_string(),
                Step::Compiled(k) => match compiled_number.get(&k) {
                    Some(n) => format!("compiled read %{n}"),
                    None => "compiled read %?".to_string(),
                },
                Step::CompiledRows(k) => match compiled_number.get(&k) {
                    Some(n) => format!("rows of compiled read %{n}"),
                    None => "rows of compiled read %?".to_string(),
                },
                Step::Notify(from) => format!("notified by {}", name(from)),
                Step::Notices => "the notices".to_string(),
                Step::Answer => "the answer".to_string(),
            }
        };
        // (statement number or none, step rank) -> lines, in trace order.
        type Group = (Option<usize>, Option<(usize, usize)>);
        let timed = self.elapsed.is_some();
        let mut groups: Vec<(Group, Vec<Shown>)> = Vec::new();
        let mut group_of: HashMap<Group, usize> = HashMap::new();
        for record in shown {
            let issuer = record.issuer;
            let statement =
                issuer.and_then(|Issuer { statement, .. }| statement.and_then(|s| number.get(&s)));
            let head = match (statement, issuer) {
                (Some(n), Some(issuer)) => format!("for %{n}, {}", step_words(issuer.step)),
                (None, Some(issuer)) => format!("for {}", step_words(issuer.step)),
                (_, None) => String::new(),
            };
            let key: Group = (statement.copied(), issuer.map(|i| step_rank(i.step)));
            let at = *group_of.entry(key).or_insert_with(|| {
                groups.push((key, Vec::new()));
                groups.len() - 1
            });
            groups[at].1.push(Shown {
                line: read_line(record, &head, style, timed),
                head,
                record,
            });
        }
        groups.sort_by_key(|(key, _)| (key.0.is_none(), key.0, key.1.is_none(), key.1));
        let mut said_others = false;
        // Each printed statement with its number, for the slowest reads.
        let mut printed: Vec<(usize, Shown)> = Vec::new();
        for (i, (key, mut lines)) in groups.into_iter().enumerate() {
            if style == Style::Snapshot {
                lines.sort_by(|a, b| a.line.cmp(&b.line));
            }
            if i == 0 && key.0.is_some() {
                out.push_str("\nreads:\n");
            }
            if key.0.is_none() && !said_others {
                out.push_str("\nnot for one statement:\n");
                said_others = true;
            }
            for shown in lines {
                let _ = writeln!(out, "%{next} = {}", shown.line);
                printed.push((next, shown));
                next += 1;
            }
        }

        match self.outcome {
            Ok(res) => answer(&mut out, res),
            Err(message) => error(&mut out, message),
        }
        if let Some(elapsed) = self.elapsed {
            timing(&mut out, elapsed, printed);
        }
        out
    }

    /// What comes before the statements: the first line, the limits, the
    /// budgets and the query with its line numbers.
    fn preamble(&self, out: &mut String) {
        out.push_str(HEADER);
        let _ = writeln!(
            out,
            "limits: read cap {}, probe cap {}, edge cap {}",
            self.ctx.eph.read_cap(),
            self.ctx.probe_cap,
            self.ctx.eph.edge_cap()
        );
        let budgets = &self.ctx.budgets;
        let _ = writeln!(
            out,
            "budgets: target walk {} references, extent walk {} rows, {} tests, {} deep",
            budgets.target_walk, budgets.extent_walk, budgets.tests, budgets.depth
        );
        out.push_str("query:\n");
        for (at, text) in self.query.lines().enumerate() {
            let _ = writeln!(out, "{:>4} | {text}", at + 1);
        }
    }

    /// One statement's value and its record.
    fn statement(
        &self,
        out: &mut String,
        n: usize,
        statement: &Rc<Statement>,
        name: &dyn Fn(usize) -> String,
    ) {
        let command = statement.command();
        let words = command.query_statement_span();
        // The words stop before the braces when the statement's braces
        // hold statements of their own; otherwise they are all of it.
        let braces = if words.end() < command.span().end() {
            " { … }"
        } else {
            ""
        };
        // A statement the run never reached (it failed first) has no
        // selection to ask for.
        let selection = statement
            .is_computed(self.ctx)
            .then(|| statement.get_selection(self.ctx))
            .flatten();
        let value = match selection {
            Some(selection) => {
                let symbols: BTreeSet<i64> = selection.nodes.iter().map(|n| n.symbol.id).collect();
                let (cut, len) = match selection.instance_ids() {
                    Operand::Whole(ids) => (false, ids.len()),
                    Operand::Cut(ids) => (true, ids.len()),
                };
                format!(
                    "{} ({})",
                    set_value("Instance", cut, len),
                    plural(symbols.len(), "symbol", "symbols")
                )
            }
            None => "no selection".to_string(),
        };
        let _ = writeln!(
            out,
            "%{n} = statement `{}{braces}` line {} : {value}",
            words.as_str().trim(),
            line(words)
        );

        let parent = statement
            .written_parent()
            .map(|p| statement_key(&p))
            .filter(|key| *key != statement_key(self.root));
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
}

/// The explanation of a query that could not be run at all (it does not
/// parse, it names a project that is not indexed): the error alone.
pub fn refused(message: &str) -> String {
    refused_in(message, Sections::All)
}

/// [`refused`], in the sections asked for: the plan sections of a query
/// that could not be run are its error alone.
pub fn refused_in(message: &str, sections: Sections) -> String {
    let mut out = String::new();
    if sections == Sections::All {
        out.push_str(HEADER);
    }
    error(&mut out, message);
    out
}

/// The plan's own values (the conditions and the operands: the statements
/// are printed above) and where SQL ends: the placed plan
/// ([`crate::plan::place_reads`]).
/// What the compiled cores read and kept, and the cores that fell back to
/// the worklist; each compiled read a value `%n` from `next` on.  Returns
/// each read's value by its position among the request's compiled reads.
/// Prints nothing when nothing was compiled or fell back (the switch off).
fn compiled(
    out: &mut String,
    facts: &crate::statement::compiled::CompiledFacts,
    next: &mut usize,
) -> HashMap<usize, usize> {
    let mut numbers = HashMap::new();
    if facts.cores.is_empty() && facts.fallbacks.is_empty() {
        return numbers;
    }
    let numbered = |values: &[usize]| {
        values
            .iter()
            .map(|v| format!("%{v}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    out.push_str("\ncompiled:\n");
    for core in &facts.cores {
        let _ = writeln!(
            out,
            "core {}, lines {}; read from root %{}",
            numbered(&core.statements),
            numbered(&core.conditions),
            core.root
        );
        numbers.insert(core.read, *next);
        let _ = writeln!(
            out,
            "%{} = compiled read of the core from %{}: walked outward keeping pairs, survivors \
             kept inward, each statement read back out from what its neighbour kept",
            *next, core.root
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
        *next += 1;
    }
    for fallback in &facts.fallbacks {
        let _ = writeln!(
            out,
            "core {}: answered by the worklist: {}",
            numbered(&fallback.statements),
            fallback.why
        );
    }
    numbers
}

/// The IR's conditions and operands, then where SQL ends: `placed`, the
/// placement the engine made of the trees `trees` (by position).
fn plan(out: &mut String, ir: &crate::plan::Ir, placed: &crate::plan::Placed, trees: &[usize]) {
    use crate::plan::place::{Driver, Placement, ReadMode, RootWhy, Stage, WalkKind};
    use crate::plan::{Op, Source};

    let mut values = ir
        .instructions()
        .iter()
        .filter(|i| !matches!(i.op, Op::Statement(_)))
        .peekable();
    if values.peek().is_some() {
        out.push_str("\nplan:\n");
    }
    for instruction in values {
        let row = instruction.op.row_type().word();
        match &instruction.op {
            Op::Condition(c) => {
                let visits: Vec<&str> = c.visits().into_iter().map(|r| r.word()).collect();
                let _ = writeln!(
                    out,
                    "%{} = condition %{} in %{}: {} : Set<{row}, unread>, visits {}",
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
                    "%{} = operand of %{}: `{}`, {source} : Set<{row}, unread>",
                    instruction.value, o.statement, o.text
                );
            }
            Op::Statement(_) => {}
        }
    }

    out.push_str("\nwhere SQL ends:\n");
    let numbered = |values: &[usize]| {
        values
            .iter()
            .map(|v| format!("%{v}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    for core in &placed.cores {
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
        let lines = if core.conditions.is_empty() {
            String::new()
        } else {
            format!(", lines {}", numbered(&core.conditions))
        };
        let _ = writeln!(out, "core {}{lines}; {root}", numbered(&core.statements));
    }
    for (at, read) in placed.reads.iter().enumerate() {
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
    // What was placed nowhere (a core that stopped), of the trees placed.
    let unplaced: Vec<usize> = ir
        .instructions()
        .iter()
        .map(|i| i.value)
        .filter(|v| ir.tree_of(*v).is_some_and(|t| trees.contains(&t)))
        .filter(|v| !placed.placement.contains_key(v))
        .collect();
    if !unplaced.is_empty() {
        let _ = writeln!(out, "not placed: {}", numbered(&unplaced));
    }
    debug_assert!(placed
        .placement
        .values()
        .all(|p| matches!(p, Placement::Read(r) | Placement::Fused { read: r, .. } if *r < placed.reads.len())));
    for stop in &placed.stops {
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
