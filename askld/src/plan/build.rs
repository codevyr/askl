//! The IR of a query, built from its statement records, and the counts the
//! execution's probes found for it.
//!
//! [`of_query`] builds it from the parse alone, with no database: it builds
//! the dependency graph, refuses a top-level statement that names nothing,
//! marks the roles, and numbers the statements.  The execution starts from
//! it, so the records the IR is built from are written once, by it.
//!
//! The statements are numbered in the order given, which is the order
//! `askl explain` prints them (pre-order of the query, `scope::visit`), so a
//! statement's instruction has the number of its statement value.  Then, for
//! each statement in the same order, its condition (the line to its parent,
//! when both are in a core and the statement is not drawn), its
//! operands, in the order written, and the set steps over them.
//!
//! A `context` line, which the explanation prints among the statements, is
//! no instruction.
//!
//! OPEN (A3), each the conservative reading, with the alternatives in the
//! unit's report:
//! - an optional statement's line is no condition: an optional statement
//!   is read after its core from what the core kept (`2-algebra.md` §5),
//!   so its line is part of its own read;
//! - a drawn statement (`forced`) has no condition (decision 15/16: "no
//!   condition"); it is read by its own words, a core of its own when it is
//!   in the core;
//! - a label use is an operand whose provider is the statement that
//!   defines the label, in an earlier top-level statement (the label order
//!   of L3); its value is the provider's value as the engine left it.

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use super::{
    ConditionOp, Count, Counts, Instruction, Ir, Kind, Op, OperandOp, SetStepOp, Source,
    StageCount, StatementOp, Value, Words,
};
use crate::command::LabeledStatements;
use crate::execution_context::{statement_key, ExecutionContext};
use crate::execution_state::DependencyRole;
use crate::parser::Rule;
use crate::statement::hidden::hidden_set;
use crate::statement::role::word_names_a_start;
use crate::statement::{ChildKind, Role, Statement};
use crate::verb::{SetExpression, Verb};

/// A statement as `askl explain` prints it: its words, with `{ … }` for
/// braces that hold statements, else its text as written (`"g" { }`).  Not
/// its name in a message ([`crate::command::Command::name`]): the IR shows
/// the statement's braces, and a message names the statement by its words.
pub(crate) fn statement_text(statement: &Statement) -> String {
    let command = statement.command();
    match (command.words(), command.holds_statements()) {
        (Some(words), true) => format!("{} {{ … }}", words.as_str().trim()),
        _ => command.span().as_str().trim().to_string(),
    }
}

/// The IR of `statements` (in pre-order, the query's own root left out),
/// the query's root given by its identity ([`statement_key`]), and the
/// number of each statement by identity.
pub(crate) fn of_statements_under(
    statements: &[Rc<Statement>],
    root_key: usize,
) -> (Ir, HashMap<usize, Value>) {
    let numbers: HashMap<usize, Value> = statements
        .iter()
        .enumerate()
        .map(|(i, s)| (statement_key(s), i + 1))
        .collect();
    let parent_of = |s: &Rc<Statement>| {
        s.written_parent()
            .map(|p| statement_key(&p))
            .filter(|key| *key != root_key)
            .and_then(|key| numbers.get(&key).copied())
    };

    // The top-level statement each statement is written in, by position.
    let mut trees: HashMap<Value, usize> = HashMap::new();
    let mut next_tree = 0;
    for (i, s) in statements.iter().enumerate() {
        let value = i + 1;
        let tree = match parent_of(s) {
            None => {
                next_tree += 1;
                next_tree - 1
            }
            Some(p) => trees[&p],
        };
        trees.insert(value, tree);
    }

    let mut next = statements.len() + 1;
    let mut statement_ops = Vec::new();
    let mut later = Vec::new();
    for (i, s) in statements.iter().enumerate() {
        let value = i + 1;
        // A `context` line holds words for its block and is no statement:
        // it has no instruction (its number stays its explanation's).
        if s.is_context_line() {
            continue;
        }
        let parent = parent_of(s);
        let role = s.get_state().role;
        let kind = match s.kind() {
            ChildKind::Plain => Kind::Plain,
            ChildKind::Some => Kind::Some,
            ChildKind::No => Kind::No,
            ChildKind::Drawn(_) => Kind::Drawn,
        };
        let command = s.command();
        let tests_name = command
            .all_verbs()
            .any(|v| !v.is_source() && word_names_a_start(v.as_ref()));

        // The condition: a line of a core.  The line of a `no` child is a
        // test of its parent of its own, whatever the parent's role.
        if let Some(p) = parent {
            let parent_role = statements[p - 1].get_state().role;
            if kind == Kind::No {
                later.push(Instruction {
                    value: next,
                    op: Op::Antijoin(ConditionOp {
                        parent: p,
                        child: value,
                        edge: s.edge_expr().row_test(),
                    }),
                });
                next += 1;
            } else if role == Role::Required && parent_role == Role::Required && kind != Kind::Drawn
            {
                later.push(Instruction {
                    value: next,
                    op: Op::Condition(ConditionOp {
                        parent: p,
                        child: value,
                        edge: s.edge_expr().row_test(),
                    }),
                });
                next += 1;
            }
        }

        // The operands.
        let mut operands = Vec::new();
        // Each operand's value by where its source is written.
        let mut operand_at: HashMap<usize, Value> = HashMap::new();
        // Its sources as the estimator compares them ([`Words::sources`]).
        let mut sources = Some(BTreeSet::new());
        for verb in command.all_verbs().filter(|v| v.is_source()) {
            let source = match (verb.label_used(), verb.name()) {
                (Some(label), _) => Source::Label {
                    provider: provider(s, label).and_then(|p| numbers.get(&p).copied()),
                },
                (None, "all") => Source::All,
                (None, _) => Source::Materialised,
            };
            sources = match (sources, source) {
                (_, Source::All) | (None, _) => None,
                (Some(mut written), Source::Label { provider }) => {
                    written.insert(format!("{} of {provider:?}", verb_text(verb.as_ref())));
                    Some(written)
                }
                (Some(mut written), Source::Materialised) => {
                    written.insert(verb_text(verb.as_ref()));
                    Some(written)
                }
            };
            operands.push(next);
            operand_at.insert(verb.span().start(), next);
            later.push(Instruction {
                value: next,
                op: Op::Operand(OperandOp {
                    statement: value,
                    source,
                    text: verb_text(verb.as_ref()),
                }),
            });
            next += 1;
        }

        // The set steps of its head, over its operands, in the order written
        // (`crate::verb::SetExpression`).
        if let Some(expression) = command.set_expression().filter(|e| e.is_step()) {
            set_steps(expression, value, &operand_at, &mut next, &mut later);
        }

        statement_ops.push(Instruction {
            value,
            op: Op::Statement(StatementOp {
                tree: trees[&value],
                parent,
                role,
                kind,
                tests_name,
                words: Some(Words {
                    conjuncts: conjuncts(s),
                    // No source written: its own read reads `all`.
                    sources: sources.filter(|written| !written.is_empty()),
                }),
                quiet: s.is_quiet(),
                operands,
                text: statement_text(s),
            }),
        });
    }
    // Statements first; the rest were numbered after them in order.
    statement_ops.extend(later);
    (Ir::new(statement_ops), numbers)
}

/// The value of `expression`, a statement's head: an operand's value, or a
/// set step numbered from `next`, after the steps it is over.
fn set_steps(
    expression: &SetExpression,
    statement: Value,
    operands: &HashMap<usize, Value>,
    next: &mut Value,
    later: &mut Vec<Instruction>,
) -> Value {
    match expression {
        SetExpression::Operand { at, .. } => operands[at],
        SetExpression::Filtered { inner, .. } => set_steps(inner, statement, operands, next, later),
        SetExpression::Step {
            word,
            left,
            right,
            instances,
            ..
        } => {
            let left = set_steps(left, statement, operands, next, later);
            let right = set_steps(right, statement, operands, next, later);
            later.push(Instruction {
                value: *next,
                op: Op::SetStep(SetStepOp {
                    statement,
                    word: *word,
                    left,
                    right,
                    by_rows: *instances,
                }),
            });
            *next += 1;
            *next - 1
        }
    }
}

/// The conditions a row of the statement's own read meets, as written
/// ([`Words::conjuncts`]): every predicate term that holds for it that is no
/// source and not the unit, and each term of its hidden set.
fn conjuncts(statement: &Statement) -> BTreeSet<String> {
    let command = statement.command();
    let tests = command
        .predicate_terms()
        .iter()
        .filter(|term| !(term.is_source() || term.is_unit()))
        .map(|term| format!("test {}", verb_text(term.as_ref())));
    let hidden = hidden_set(command)
        .into_iter()
        .map(|term| format!("shown {term:?}"));
    tests.chain(hidden).collect()
}

/// A verb as written.
fn verb_text(verb: &dyn Verb) -> String {
    verb.span().as_str().trim().to_string()
}

/// The statement that defines `label` for `user`: among the statements it
/// uses, by identity.
fn provider(user: &Rc<Statement>, label: &str) -> Option<usize> {
    user.get_state()
        .dependencies
        .iter()
        .filter(|d| {
            matches!(
                d.dependency_role,
                DependencyRole::User | DependencyRole::PreSeedLabel(_)
            )
        })
        .find(|d| {
            d.dependency
                .command()
                .get_labels()
                .iter()
                .any(|l| l == label)
        })
        .map(|d| statement_key(&d.dependency))
}

/// What the execution found that the placement reads: for each statement,
/// its wave-0 probe on its own words (bound by no neighbour: the
/// instruction "by itself"), exact when it resolved, more than the probe
/// cap when it capped; for each label operand, what its statement was
/// given (units U4b, M3); for each
/// label use given its labels' rows before its tree was placed (unit C1),
/// or a materialised source given its layers' rows (unit C3), those rows,
/// counted the same way, and a layer too large to give, more than the probe
/// cap; and the walks the count reads counted (unit A4d).
pub(crate) fn counts_of(
    numbers: &HashMap<usize, Value>,
    ir: &Ir,
    ctx: &ExecutionContext,
) -> Counts {
    let mut counts = Counts::default();
    for probe in ctx.probes.activations() {
        let Some(&value) = numbers.get(&probe.statement) else {
            continue;
        };
        let count = match probe.resolved {
            Some(n) => Count::Exact(n as u64),
            None => Count::MoreThan(ctx.probe_cap as u64),
        };
        counts.own.insert(value, count);
    }
    // A label operand is read with its statement (units U4b, M3: a label
    // use stands for the rows its label holds, with `symbol` every row of
    // their symbols, and its rows are those its words admit, read before
    // its tree is placed): the count of what that read gave its statement,
    // below.  A use not given its rows (a lone one, read after its tree's
    // cores) is not counted: its label's kept rows are not its rows (a
    // container label holds every place, a marked one every instance).
    let key_of: HashMap<Value, usize> = numbers.iter().map(|(&k, &v)| (v, k)).collect();
    for instruction in ir.instructions() {
        let Op::Operand(OperandOp {
            statement,
            source: Source::Label {
                provider: Some(_), ..
            },
            ..
        }) = &instruction.op
        else {
            continue;
        };
        let Some(key) = key_of.get(statement) else {
            continue;
        };
        let count = if let Some(given) = ctx.compiled.given.get(key) {
            let n = given.ids.len() as u64;
            if given.cut {
                Count::MoreThan(n)
            } else {
                Count::Exact(n)
            }
        } else if ctx.compiled.layered.contains_key(key) {
            Count::MoreThan(ctx.probe_cap as u64)
        } else {
            continue;
        };
        counts.own.insert(instruction.value, count);
    }
    // A label use given the rows its labels hold before its tree was
    // placed (units C1, U4b, M3, `statement::given`): those rows are its own,
    // read by themselves, exact when no label was cut, more than what it
    // was given when one was.
    for (key, given) in ctx.compiled.given.iter() {
        let Some(&value) = numbers.get(key) else {
            continue;
        };
        let n = given.ids.len() as u64;
        let count = if given.cut {
            Count::MoreThan(n)
        } else {
            Count::Exact(n)
        };
        counts.own.insert(value, count);
    }
    // A statement of a core read in stages (unit G1a, `statement::staged`):
    // what its stages found, its rows counted exact when whole and more
    // than what it kept when cut.
    for (key, staged) in ctx.compiled.staged.iter() {
        let Some(&value) = numbers.get(key) else {
            continue;
        };
        let n = staged.ids.len() as u64;
        let (count, stage) = match &staged.how {
            crate::statement::staged::StagedHow::Whole => (Count::Exact(n), StageCount::Whole),
            crate::statement::staged::StagedHow::Cut { from, ring } => (
                Count::MoreThan(n),
                StageCount::Cut {
                    from: from.clone(),
                    ring: ring.clone(),
                },
            ),
            crate::statement::staged::StagedHow::Handed => (Count::MoreThan(n), StageCount::Handed),
        };
        counts.own.insert(value, count);
        counts.stages.insert(value, stage);
    }
    // A materialised source whose layers' rows were too many to give (unit
    // C3, `statement::given`): more than the probe cap, as a wave-0 probe
    // that capped counts its statement.
    for key in ctx.compiled.layered.keys() {
        if let Some(&value) = numbers.get(key) {
            counts
                .own
                .insert(value, Count::MoreThan(ctx.probe_cap as u64));
        }
    }
    // The walks counted after wave 0 to choose a compiled core's root (unit
    // A4d), by the child statement of the line
    // walked: each statement is the child of one line.
    if !ctx.compiled.walk_counts.is_empty() {
        let line_of: HashMap<Value, Value> = ir.conditions().map(|(v, c)| (c.child, v)).collect();
        for ((child, walk), count) in &ctx.compiled.walk_counts {
            let Some(line) = numbers.get(child).and_then(|c| line_of.get(c)) else {
                continue;
            };
            counts.walks.insert((*line, *walk), *count);
        }
    }
    counts
}

/// The IR of the query whose root is `root`, built from the parse alone,
/// with no database: the statements in pre-order (the root left out), the
/// IR, and the number of each statement by identity ([`statement_key`]).
///
/// The one owner of the dependency graph, the top-level refusal and the
/// roles: the execution starts from it (`Statement::compute_nodes`), and
/// the graph pushes onto the statements' records, so it is built once per
/// parsed query.  `Err` is the refusal of the first top-level statement, in
/// the order written, that starts from nothing definite or is drawn; the
/// roles are not marked then.
pub(crate) fn of_query(
    root: &Statement,
) -> Result<(Vec<Rc<Statement>>, Ir, HashMap<usize, Value>), pest::error::Error<Rule>> {
    let mut labeled_statements = LabeledStatements::new();
    let mut statements = vec![];
    crate::scope::visit(root.scope(), &mut |statement| {
        statements.push(statement.clone());
        labeled_statements.remember(statement);
        Ok(true)
    })?;

    // Build the dependency graph first: `run_trees` reads
    // `DependencyRole::PreSeedLabel` edges to resolve `@label` references
    // (each dependency lives in an earlier, fully-run tree, the parse-time
    // ordering rule), the budget gate in `stage_read` consults all edges,
    // and the IR reads a label use's provider from them ([`provider`]).
    // See `Statement::build_dependency_graph`.
    root.build_dependency_graph(&labeled_statements)?;

    // A top-level statement that starts from nothing definite, or a drawn
    // one, is refused before anything runs (`anchor`): the first of them,
    // in the order written.
    if let Some(refused) = statements.iter().find_map(|s| s.refused()) {
        return Err(refused);
    }

    root.mark_roles(&statements);

    let root_key = root as *const Statement as usize;
    let (ir, numbers) = of_statements_under(&statements, root_key);
    Ok((statements, ir, numbers))
}
