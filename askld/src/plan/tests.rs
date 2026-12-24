//! Pure tests of the plan: the IR a query builds, and `place_reads` rule by
//! rule, each with a case that would break it.

use super::place::{Bound, Driver, Placement, ReadMode, RootWhy, Stage, Stop, WalkKind};
use super::*;
use crate::statement::Role;
use index::edge::Edge;
use std::collections::BTreeSet;

// ---- building IRs by hand -------------------------------------------------

/// A statement of the first tree.
fn st(parent: Option<Value>, role: Role, tests_name: bool) -> Op {
    Op::Statement(StatementOp {
        tree: 0,
        parent,
        role,
        kind: Kind::Plain,
        tests_name,
        words: None,
        quiet: false,
        operands: Vec::new(),
        text: String::new(),
    })
}

/// The words of a statement read from a parse ([`Words`]): its conjuncts,
/// and its sources (`None`: it reads `all`).
fn words(conjuncts: &[&str], sources: Option<&[&str]>) -> Option<Words> {
    Some(Words {
        conjuncts: conjuncts.iter().map(|c| c.to_string()).collect(),
        sources: sources.map(|s| s.iter().map(|s| s.to_string()).collect()),
    })
}

fn named(parent: Option<Value>, text: &str) -> Op {
    match st(parent, Role::Required, true) {
        Op::Statement(s) => Op::Statement(StatementOp {
            text: text.to_string(),
            ..s
        }),
        _ => unreachable!(),
    }
}

fn line(parent: Value, child: Value, edge: Edge) -> Op {
    Op::Condition(ConditionOp {
        parent,
        child,
        edge,
        pair: None,
    })
}

fn ir(ops: Vec<(Value, Op)>) -> Ir {
    Ir::new(
        ops.into_iter()
            .map(|(value, op)| Instruction { value, op })
            .collect(),
    )
}

fn counts(own: &[(Value, Count)]) -> Counts {
    Counts {
        own: own.iter().copied().collect(),
        walks: Default::default(),
        stages: Default::default(),
    }
}

fn exact(n: u64) -> Count {
    Count::Exact(n)
}

/// Capped by a probe of 1,000.
fn capped() -> Count {
    Count::MoreThan(1000)
}

fn place(ir: &Ir, counts: &Counts) -> Placed {
    place_reads(ir, counts, &Budgets::default())
}

/// The read an instruction went to, read by itself.
fn read_of(placed: &Placed, value: Value) -> &place::Read {
    match placed.placement.get(&value) {
        Some(Placement::Read(at)) => &placed.reads[*at],
        other => panic!("%{value} is not read by itself: {other:?}\n{placed:#?}"),
    }
}

/// The read an instruction was fused into, and how deep.
fn fused_in(placed: &Placed, value: Value) -> (usize, usize) {
    match placed.placement.get(&value) {
        Some(Placement::Fused { read, depth }) => (*read, *depth),
        other => panic!("%{value} is not fused: {other:?}\n{placed:#?}"),
    }
}

// ---- the IR ---------------------------------------------------------------

/// The IR of `query`, parsed and built by [`build::of_query`], with no
/// database.
fn ir_of(query: &str) -> Ir {
    let root = crate::parser::parse(query).expect("the query parses");
    let (_, ir, _) = build::of_query(&root).expect("the query is not refused");
    ir
}

/// The IR is built from the parse alone: no database, no execution.  The
/// dependency graph gives the label use its provider, the roles give the
/// optional statement its role, and each statement's record says the role it
/// was given.
#[test]
fn the_ir_is_built_from_the_parsed_query_alone() {
    let root = crate::parser::parse("@x \"a\";\n\"main\" { \"b\" { func }; #x }")
        .expect("the query parses");
    let (statements, ir, numbers) = build::of_query(&root).expect("the query is not refused");
    let words: Vec<String> = ir
        .instructions()
        .iter()
        .map(|i| match &i.op {
            Op::Statement(s) => format!("%{} statement {} {:?}", i.value, s.text, s.role),
            Op::Condition(c) => format!("%{} condition %{} on %{}", i.value, c.child, c.parent),
            Op::Antijoin(c) => format!("%{} antijoin %{} on %{}", i.value, c.child, c.parent),
            Op::Operand(o) => format!(
                "%{} operand {} of %{} {:?}",
                i.value, o.text, o.statement, o.source
            ),
            Op::SetStep(o) => format!(
                "%{} {} %{} %{} of %{}",
                i.value,
                o.word.word(),
                o.left,
                o.right,
                o.statement
            ),
        })
        .collect();
    assert_eq!(
        words,
        vec![
            "%1 statement @x \"a\" Required",
            "%2 statement \"main\" { … } Required",
            "%3 statement \"b\" { … } Required",
            "%4 statement func Optional",
            "%5 statement #x Required",
            "%6 condition %3 on %2",
            "%7 condition %5 on %2",
            "%8 operand #x of %5 Label { provider: Some(1) }",
        ],
        "{ir:#?}"
    );
    // The statements, in pre-order, are numbered as the IR numbers them and
    // carry the roles it was built from.
    let roles: Vec<(Value, Role)> = statements
        .iter()
        .map(|s| {
            (
                numbers[&crate::execution_context::statement_key(s)],
                s.get_state().role,
            )
        })
        .collect();
    assert_eq!(
        roles,
        vec![
            (1, Role::Required),
            (2, Role::Required),
            (3, Role::Required),
            (4, Role::Optional),
            (5, Role::Required),
        ]
    );
}

/// A top-level statement that names nothing is refused before any IR is
/// built, with the message the engine refuses it with.
#[test]
fn a_top_level_statement_that_names_nothing_has_no_ir() {
    let root = crate::parser::parse("\"a\";\nfunc").expect("the query parses");
    let Err(refused) = build::of_query(&root) else {
        panic!("`func` names nothing and is refused");
    };
    assert_eq!(
        refused.to_string(),
        " --> 2:1\n  |\n2 | func\n  | ^--^\n  |\n  = `func` starts from nothing \
         definite, so it selects nothing: no statement in it names a start (a name such as \
         `\"main\"`, a glob such as `g\"vfs_*\"`, or a source such as `search(\"…\")` or \
         `#label`).  To start from every match, write `all where func` (budget-bounded)"
    );
}

/// A `no` child (`DECISIONS.md` §4j, unit NO1) is a component of its own:
/// required by itself (with the statements of its braces it is required
/// toward), and its line to the parent is an antijoin, not a condition,
/// whatever the parent's role.  It starts nothing for the parent: `func` in
/// the second query lies between nothing, and is optional.
#[test]
fn a_no_child_is_an_antijoin_of_its_own_component() {
    let words = |query: &str| -> Vec<String> {
        let root = crate::parser::parse(query).expect("the query parses");
        let (_, ir, _) = build::of_query(&root).expect("the query is not refused");
        ir.instructions()
            .iter()
            .filter_map(|i| match &i.op {
                Op::Statement(s) => Some(format!(
                    "%{} statement {} {:?} {:?}",
                    i.value, s.text, s.kind, s.role
                )),
                Op::Condition(c) => Some(format!(
                    "%{} condition %{} on %{}",
                    i.value, c.child, c.parent
                )),
                Op::Antijoin(c) => Some(format!(
                    "%{} antijoin %{} on %{}",
                    i.value, c.child, c.parent
                )),
                Op::Operand(_) | Op::SetStep(_) => None,
            })
            .collect()
    };
    assert_eq!(
        words(r#""p" { no "b" { "c" } }"#),
        vec![
            "%1 statement \"p\" { … } Plain Required",
            "%2 statement no \"b\" { … } No Required",
            "%3 statement \"c\" Plain Required",
            "%4 antijoin %2 on %1",
            "%5 condition %3 on %2",
        ]
    );
    assert_eq!(
        words(r#""p" { func { no "b" } }"#),
        vec![
            "%1 statement \"p\" { … } Plain Required",
            "%2 statement func { … } Plain Optional",
            "%3 statement no \"b\" No Required",
            "%4 antijoin %3 on %2",
        ]
    );
}

/// One instruction per statement, per condition (a line of a core), per
/// set operand and per set step; an optional statement's line is no condition; the statements
/// keep the numbers `askl explain` gives them, the rest come after.
#[test]
fn the_ir_has_one_instruction_per_statement_condition_and_operand() {
    let query = "@x \"a\";\n@y \"c\";\n\"main\" { \"b\" { func }; #x union #y }";
    let ir = ir_of(query);
    let words: Vec<String> = ir
        .instructions()
        .iter()
        .map(|i| match &i.op {
            Op::Statement(s) => format!(
                "%{} statement {} tree {} parent {:?} {:?}",
                i.value, s.text, s.tree, s.parent, s.role
            ),
            Op::Condition(c) => format!("%{} condition %{} on %{}", i.value, c.child, c.parent),
            Op::Antijoin(c) => format!("%{} antijoin %{} on %{}", i.value, c.child, c.parent),
            Op::Operand(o) => format!(
                "%{} operand {} of %{} {:?}",
                i.value, o.text, o.statement, o.source
            ),
            Op::SetStep(o) => format!(
                "%{} {} %{} %{} of %{}",
                i.value,
                o.word.word(),
                o.left,
                o.right,
                o.statement
            ),
        })
        .collect();
    assert_eq!(
        words,
        vec![
            "%1 statement @x \"a\" tree 0 parent None Required",
            "%2 statement @y \"c\" tree 1 parent None Required",
            "%3 statement \"main\" { … } tree 2 parent None Required",
            "%4 statement \"b\" { … } tree 2 parent Some(3) Required",
            "%5 statement func tree 2 parent Some(4) Optional",
            "%6 statement #x union #y tree 2 parent Some(3) Required",
            "%7 condition %4 on %3",
            "%8 condition %6 on %3",
            "%9 operand #x of %6 Label { provider: Some(1) }",
            "%10 operand #y of %6 Label { provider: Some(2) }",
            "%11 union %9 %10 of %6",
        ],
        "{ir:#?}"
    );
    // Row types: a statement and a line are instances; a label is its
    // symbols.
    assert_eq!(ir.get(3).unwrap().row_type(), RowType::Instance);
    assert_eq!(ir.get(7).unwrap().row_type(), RowType::Instance);
    assert_eq!(ir.get(9).unwrap().row_type(), RowType::Symbol);
    match ir.get(7) {
        Some(Op::Condition(c)) => {
            assert_eq!(c.visits(), vec![RowType::Reference, RowType::Instance])
        }
        other => panic!("{other:?}"),
    }
}

/// A `context` line is no statement of the plan: it has no instruction,
/// and the statements keep their numbers.
#[test]
fn a_context_line_is_no_instruction() {
    let ir = ir_of("context project(\"p\"); \"a\" { \"b\" }");
    let values: Vec<Value> = ir.instructions().iter().map(|i| i.value).collect();
    assert_eq!(values, vec![2, 3, 4], "{ir:#?}");
    assert!(ir.statement(1).is_none());
    assert_eq!(ir.statement(2).unwrap().text, "\"a\" { … }");
    let placed = place(&ir, &counts(&[(2, exact(1)), (3, exact(1))]));
    assert!(placed.placement.keys().all(|v| *v != 1), "{placed:#?}");
}

/// THE WORDS OF A STATEMENT (unit E3, law 2), as the estimator compares
/// them: its conjuncts, each as written (the tests that hold for it, its
/// block's `context` lines among them, and its hidden set), and its sources
/// (`None`: it reads `all`, written or not, or a union with it).
#[test]
fn the_words_of_a_statement_are_its_conjuncts_and_sources() {
    let words_of = |query: &str, text: &str| {
        let ir = ir_of(query);
        let found = ir.statements().find(|(_, s)| s.text == text);
        let (_, s) = found.unwrap_or_else(|| panic!("`{text}` in {ir:#?}"));
        s.words.clone().expect("built from a parse")
    };
    let set = |c: &[&str]| -> BTreeSet<String> { c.iter().map(|c| c.to_string()).collect() };
    let all = words_of("all { some func }", "all { … }");
    assert_eq!(
        (all.conjuncts.clone(), all.sources.clone()),
        (set(&[]), None)
    );
    let func = words_of("all { some func }", "some func");
    assert_eq!(
        (func.conjuncts.clone(), func.sources.clone()),
        (set(&["test func"]), None)
    );
    assert!(func.no_larger_than(&all) && !all.no_larger_than(&func));
    let some = words_of("all { some }", "some");
    assert_eq!(some, all, "no test and no source: the words of `all`");
    let file = words_of("all where file { some func }", "all where file { … }");
    assert_eq!(file.conjuncts, set(&["test file"]));
    assert!(!file.no_larger_than(&func) && !func.no_larger_than(&file));
    // A `context` line's test holds for the statements of its block.
    let held = words_of("context project(\"p\"); all { some func }", "some func");
    assert_eq!(held.conjuncts, set(&["test project(\"p\")", "test func"]));
    // A union with `all` reads `all`; a label use is its label and the
    // statement that defines it.
    let union = words_of("@x \"a\"; all union #x { some func }", "all union #x { … }");
    assert_eq!(union.sources, None);
    let label = words_of("@x \"a\"; #x where func", "#x where func");
    assert_eq!(label.sources, Some(set(&["#x of Some(1)"])));
    assert!(label.no_larger_than(&func) && !func.no_larger_than(&label));
    // The hidden set is a conjunct: hiding more is no larger; showing again
    // what nothing hid is no word at all.
    let hidden = words_of("all { some func hide(\"x\") }", "some func hide(\"x\")");
    assert_eq!(hidden.conjuncts.len(), 2, "{hidden:?}");
    assert!(hidden.no_larger_than(&func) && !func.no_larger_than(&hidden));
    let unhidden = words_of("all { some func unhide }", "some func unhide");
    assert_eq!(unhidden, func);
}

// ---- the root -------------------------------------------------------------

/// A core is read from its smallest whole statement.
#[test]
fn the_root_is_the_smallest_whole_statement() {
    let ir = ir(vec![
        (1, named(None, "\"a\"")),
        (2, named(Some(1), "\"b\"")),
        (3, line(1, 2, Edge::ALL)),
    ]);
    let placed = place(&ir, &counts(&[(1, exact(5)), (2, exact(2))]));
    assert_eq!(placed.cores.len(), 1);
    assert_eq!(placed.cores[0].root, 2);
    assert_eq!(placed.cores[0].why, RootWhy::Cheapest(Some(exact(2))));
    assert_eq!(placed.cores[0].statements, vec![1, 2]);
    assert_eq!(placed.cores[0].conditions, vec![3]);
}

/// A tie goes to the statement written first, whatever order the counts
/// were found in: the choice is deterministic and reads no hash order.
#[test]
fn a_tie_for_the_root_goes_to_the_statement_written_first() {
    let ir = ir(vec![
        (1, named(None, "\"a\"")),
        (2, named(Some(1), "\"b\"")),
        (3, named(Some(1), "\"c\"")),
        (4, line(1, 2, Edge::ALL)),
        (5, line(1, 3, Edge::ALL)),
    ]);
    for order in [[1, 2, 3], [3, 2, 1], [2, 3, 1]] {
        let mut c = Counts::default();
        for v in order {
            c.own.insert(v, if v == 1 { exact(9) } else { exact(4) });
        }
        let placed = place(&ir, &c);
        assert_eq!(placed.cores[0].root, 2, "{order:?}");
    }
    // Every statement as large: the first.
    let placed = place(&ir, &counts(&[(1, exact(4)), (2, exact(4)), (3, exact(4))]));
    assert_eq!(placed.cores[0].root, 1);
}

/// WITH NOTHING WHOLE (rule 10 under unit E4): every statement that names
/// a start is an alternative, its own read cut or not counted, so nothing
/// is known of its work: the lower number, `why=first`.  A cut count
/// stopped lower does not rank first any more (its work is no better known
/// than "more than"), and a statement whose own read was cut comes after
/// one never read (known cut, it is not read where another may be whole);
/// a `some` statement, which names nothing, never roots.
#[test]
fn with_nothing_whole_the_first_side_that_names_a_start_is_the_root() {
    let some = Op::Statement(StatementOp {
        kind: Kind::Some,
        ..match st(Some(1), Role::Required, false) {
            Op::Statement(s) => s,
            _ => unreachable!(),
        }
    });
    let ir = ir(vec![
        (1, named(None, "\"a\"")),
        (2, some),
        (3, named(Some(2), "\"b\"")),
        (4, named(Some(2), "\"c\"")),
        (5, line(1, 2, Edge::ALL)),
        (6, line(2, 3, Edge::ALL)),
        (7, line(2, 4, Edge::ALL)),
    ]);
    for (c, root) in [
        (counts(&[(1, capped()), (3, capped()), (4, capped())]), 1),
        (
            counts(&[(1, Count::MoreThan(40_000)), (3, capped()), (4, capped())]),
            1,
        ),
        (Counts::default(), 1),
        // A read already made and cut is known cut: one never read first.
        (counts(&[(1, Count::MoreThan(40_000)), (3, capped())]), 4),
    ] {
        let placed = place(&ir, &c);
        assert_eq!(placed.cores[0].root, root, "{c:?}");
        assert_eq!(placed.cores[0].why, RootWhy::First);
    }
    // One whole: it is cheaper for certain than any cut one.
    let placed = place(&ir, &counts(&[(1, capped()), (4, exact(900))]));
    assert_eq!(placed.cores[0].root, 4);
    assert_eq!(placed.cores[0].why, RootWhy::Cheapest(Some(exact(900))));
}

// ---- rule 1 ---------------------------------------------------------------

/// RULE 1: NEVER SPLIT ACROSS A CUT VALUE.  `"a" { m { "b" } }` with `m`
/// cut: `m` is fused, and so is everything read through it, into the one
/// read that walks from the root: nothing is read from `m`'s cut rows.
#[test]
fn never_split_across_a_cut_value() {
    let ir = ir(vec![
        (1, named(None, "\"a\"")),
        (2, named(Some(1), "m")),
        (3, named(Some(2), "\"b\"")),
        (4, line(1, 2, Edge::ALL)),
        (5, line(2, 3, Edge::ALL)),
    ]);
    // "a" large enough that the read from "b" is the cheaper (unit E4).
    let placed = place(
        &ir,
        &counts(&[(1, exact(300)), (2, capped()), (3, exact(2))]),
    );
    assert_eq!(placed.cores[0].root, 3);
    // The line from the root is a read of its own, walking from the root.
    let walk = read_of(&placed, 5);
    assert!(
        matches!(walk.driver, Driver::Walk { from: 3, .. }),
        "{walk:?}"
    );
    // m and the line beyond it are tests inside that read.
    let at = match placed.placement[&5] {
        Placement::Read(at) => at,
        _ => unreachable!(),
    };
    assert_eq!(fused_in(&placed, 2), (at, 1));
    assert_eq!(fused_in(&placed, 4), (at, 2));
    // "a" is whole: read by itself and bound inside, fenced.
    assert_eq!(read_of(&placed, 1).driver, Driver::Own);
    assert_eq!(
        placed.reads[at].bound,
        vec![Bound {
            value: 1,
            fenced: true
        }]
    );
    // "a" is read before the read it is bound into.
    assert!(matches!(placed.placement[&1], Placement::Read(a) if a < at));
    // Nothing is driven by, or bound from, the cut value.
    for read in &placed.reads {
        assert_ne!(read.of, 2, "{read:?}");
        assert!(
            !matches!(read.driver, Driver::Walk { from: 2, .. }),
            "{read:?}"
        );
        assert!(read.bound.iter().all(|b| b.value != 2), "{read:?}");
    }
    assert!(placed.stops.is_empty());
}

// ---- rule 2 ---------------------------------------------------------------

/// RULE 2: A READ BEFORE EVERY SET OPERAND.  `#x union #y`: each whole
/// operand is read by itself, before the statement that combines them in
/// the engine; an operand that was cut is fused into its consumer as a test
/// (`7-ir.md` §10.4), never read into the union.
#[test]
fn a_read_before_every_set_operand() {
    let statement = |operands: Vec<Value>| {
        Op::Statement(StatementOp {
            operands,
            ..match st(None, Role::Required, false) {
                Op::Statement(s) => s,
                _ => unreachable!(),
            }
        })
    };
    let label = |provider| {
        Op::Operand(OperandOp {
            statement: 3,
            source: Source::Label {
                provider: Some(provider),
            },
            text: String::new(),
        })
    };
    let ir = ir(vec![
        (1, named(None, "\"x\"")),
        (2, named(None, "\"y\"")),
        (3, statement(vec![4, 5])),
        (4, label(1)),
        (5, label(2)),
    ]);
    // Trees: 1 and 2 are earlier top-level statements.
    let ir = Ir::new(
        ir.instructions()
            .iter()
            .cloned()
            .map(|mut i| {
                if let Op::Statement(s) = &mut i.op {
                    s.tree = i.value.min(3) - 1;
                }
                i
            })
            .collect(),
    );
    let whole = counts(&[
        (1, exact(3)),
        (2, exact(4)),
        (3, exact(7)),
        (4, exact(3)),
        (5, exact(4)),
    ]);
    let placed = place(&ir, &whole);
    for operand in [4, 5] {
        let read = read_of(&placed, operand);
        assert_eq!(read.stage, Stage::Operand);
        assert_eq!(read.mode, ReadMode::Whole);
    }
    let combined = read_of(&placed, 3);
    assert_eq!(combined.driver, Driver::Operands(vec![4, 5]));
    // The operands' reads come before the statement's.
    let at = |v| match placed.placement[&v] {
        Placement::Read(at) => at,
        _ => unreachable!(),
    };
    assert!(at(4) < at(3) && at(5) < at(3));

    // #y cut: fused into the statement's read, not read into the union.
    let mut cut = whole.clone();
    cut.own.insert(5, Count::MoreThan(1000));
    cut.own.insert(3, Count::MoreThan(1000));
    let placed = place(&ir, &cut);
    assert_eq!(read_of(&placed, 4).stage, Stage::Operand);
    let (into, _) = fused_in(&placed, 5);
    assert_eq!(placed.reads[into].of, 3);
}

// ---- rule 4 ---------------------------------------------------------------

/// RULE 4: STAGING ONLY FROM A WHOLE STAGE.  With the root cut (no whole
/// statement) its lines are tests inside the root's own read, never reads
/// bound from the root's cut rows; with the root whole, a line is a read of
/// its own that walks from the root's ids.
#[test]
fn staging_only_from_a_whole_stage() {
    let ir = ir(vec![
        (1, named(None, "\"a\"")),
        (2, named(Some(1), "\"b\"")),
        (3, line(1, 2, Edge::ALL)),
    ]);
    let placed = place(&ir, &counts(&[(1, capped()), (2, capped())]));
    let root = read_of(&placed, 1);
    assert_eq!(root.driver, Driver::Own);
    let at = match placed.placement[&1] {
        Placement::Read(at) => at,
        _ => unreachable!(),
    };
    assert_eq!(fused_in(&placed, 3), (at, 1));
    assert_eq!(fused_in(&placed, 2), (at, 1));
    assert!(placed
        .reads
        .iter()
        .all(|r| !matches!(r.driver, Driver::Walk { .. })));

    let placed = place(&ir, &counts(&[(1, exact(3)), (2, capped())]));
    let walk = read_of(&placed, 3);
    assert!(
        matches!(walk.driver, Driver::Walk { from: 1, .. }),
        "{walk:?}"
    );
}

// ---- rule 5 ---------------------------------------------------------------

/// RULE 5, FIRST HALF: A FENCE ON EVERY WALK FROM A TARGET.  Walking from a
/// child along a reference word reads the references to it: fenced at the
/// target budget.  Its containment arm and every walk from a parent are
/// extent walks, under the extent budget, unfenced.
#[test]
fn a_fence_on_every_walk_from_a_target() {
    let ir = ir(vec![
        (1, named(None, "\"a\"")),
        (2, named(Some(1), "\"b\"")),
        (3, line(1, 2, Edge::ALL)),
    ]);
    // From the child.
    let placed = place(&ir, &counts(&[(1, capped()), (2, exact(2))]));
    let Driver::Walk { from: 2, arms } = &read_of(&placed, 3).driver else {
        panic!("{placed:#?}");
    };
    assert_eq!(arms.len(), 2);
    let refs = arms.iter().find(|a| a.walk.arm == Arm::References).unwrap();
    assert_eq!(
        (refs.kind, refs.rows, refs.budget, refs.fenced),
        (WalkKind::Target, RowType::Reference, 30_000, true)
    );
    let has = arms
        .iter()
        .find(|a| a.walk.arm == Arm::Containment)
        .unwrap();
    assert_eq!(
        (has.kind, has.rows, has.budget, has.fenced),
        (WalkKind::Extent, RowType::Instance, 500_000, false)
    );
    // From the parent.
    let placed = place(&ir, &counts(&[(1, exact(2)), (2, capped())]));
    let Driver::Walk { from: 1, arms } = &read_of(&placed, 3).driver else {
        panic!("{placed:#?}");
    };
    assert!(arms
        .iter()
        .all(|a| a.kind == WalkKind::Extent && !a.fenced && a.budget == 500_000));
}

/// RULE 5, SECOND HALF: A FENCE ON EVERY BOUND ID ARRAY THAT IS NOT THE
/// SOLE ANCHOR.  Two whole statements: the line walks from the smaller,
/// whose ids are its sole anchor (unfenced), and binds the other's as a
/// test (fenced).  A statement read from its one whole operand binds it
/// as its sole anchor, unfenced.
#[test]
fn a_fence_on_every_bound_id_array_that_is_not_the_sole_anchor() {
    let ir1 = ir(vec![
        (1, named(None, "\"a\"")),
        (2, named(Some(1), "\"b\"")),
        (3, line(1, 2, Edge::EVERY_REFERENCE)),
    ]);
    let placed = place(&ir1, &counts(&[(1, exact(2)), (2, exact(9))]));
    let line_read = read_of(&placed, 3);
    assert!(matches!(line_read.driver, Driver::Walk { from: 1, .. }));
    assert_eq!(
        line_read.bound,
        vec![Bound {
            value: 2,
            fenced: true
        }]
    );

    let ir2 = ir(vec![
        (1, named(None, "\"x\"")),
        (
            2,
            Op::Statement(StatementOp {
                tree: 1,
                operands: vec![3],
                ..match st(None, Role::Required, false) {
                    Op::Statement(s) => s,
                    _ => unreachable!(),
                }
            }),
        ),
        (
            3,
            Op::Operand(OperandOp {
                statement: 2,
                source: Source::Label { provider: Some(1) },
                text: "#x".to_string(),
            }),
        ),
    ]);
    let placed = place(
        &ir2,
        &counts(&[(1, exact(2)), (2, exact(2)), (3, exact(2))]),
    );
    let read = read_of(&placed, 2);
    assert_eq!(read.driver, Driver::Operands(vec![3]));
    assert!(read.bound.is_empty(), "{read:?}");
}

// ---- the budgets ----------------------------------------------------------

/// `"r" { m { c1; …; cg } }` with `m` cut and `w` whole operands of `m`:
/// one read holds `m`, each `ci` and its line, and the operands' ids.
fn wide(g: usize, w: usize) -> (Ir, Counts) {
    let mut ops = vec![(1, named(None, "\"r\""))];
    let mut c = counts(&[(1, exact(1)), (2, capped())]);
    let first_child = 3;
    let first_line = first_child + g;
    let first_operand = first_line + g + 1;
    let operands: Vec<Value> = (0..w).map(|k| first_operand + k).collect();
    ops.push((
        2,
        Op::Statement(StatementOp {
            operands: operands.clone(),
            text: "m".to_string(),
            ..match st(Some(1), Role::Required, true) {
                Op::Statement(s) => s,
                _ => unreachable!(),
            }
        }),
    ));
    for k in 0..g {
        ops.push((first_child + k, named(Some(2), "c")));
        c.own.insert(first_child + k, capped());
    }
    ops.push((first_line, line(1, 2, Edge::ALL)));
    for k in 0..g {
        ops.push((first_line + 1 + k, line(2, first_child + k, Edge::ALL)));
    }
    for &o in &operands {
        ops.push((
            o,
            Op::Operand(OperandOp {
                statement: 2,
                source: Source::Materialised,
                text: "search(\"x\")".to_string(),
            }),
        ));
        c.own.insert(o, exact(3));
    }
    (ir(ops), c)
}

fn tests_of_widest(placed: &Placed) -> usize {
    placed
        .reads
        .iter()
        .map(|r| r.tests.len() + r.bound.len())
        .max()
        .unwrap_or(0)
}

/// K = 48 TESTS: a read of K−1 and of K tests is placed, one of K+1 stops.
#[test]
fn one_read_holds_at_most_k_tests() {
    assert_eq!(Budgets::default().tests, 48);
    for (g, w, tests) in [(23, 0, 47), (23, 1, 48), (24, 0, 49)] {
        let (ir, c) = wide(g, w);
        let placed = place(&ir, &c);
        assert_eq!(tests_of_widest(&placed), tests, "{placed:#?}");
        let stopped = placed
            .stops
            .iter()
            .any(|s| matches!(s, Stop::TooManyTests { tests: n, .. } if *n == tests));
        assert_eq!(stopped, tests > 48, "{tests}: {:?}", placed.stops);
    }
    // The same plan under K set to its size −1, its size, its size +1.
    let (ir, c) = wide(23, 1);
    for (k, stops) in [(47, true), (48, false), (49, false)] {
        let placed = place_reads(
            &ir,
            &c,
            &Budgets {
                tests: k,
                ..Budgets::default()
            },
        );
        assert_eq!(!placed.stops.is_empty(), stops, "K = {k}");
    }
}

/// `"r" { c1 { c2 { … cn } } }` with every `ci` cut: one read nesting `n`
/// deep.
fn deep(n: usize) -> (Ir, Counts) {
    let mut ops = vec![(1, named(None, "\"r\""))];
    let mut c = counts(&[(1, exact(1))]);
    for k in 0..n {
        ops.push((2 + k, named(Some(1 + k), "c")));
        c.own.insert(2 + k, capped());
    }
    for k in 0..n {
        ops.push((2 + n + k, line(1 + k, 2 + k, Edge::ALL)));
    }
    (ir(ops), c)
}

/// D: a read nesting D−1 and D deep is placed, D+1 stops (unit D8: D = 8,
/// so a read nesting 8 levels of tests is one read and 9 is staged).
#[test]
fn one_read_nests_at_most_d_deep() {
    let budgets = Budgets {
        tests: 100,
        ..Budgets::default()
    };
    assert_eq!(budgets.depth, 8);
    for (n, stops) in [(7, false), (8, false), (9, true)] {
        let (ir, c) = deep(n);
        let placed = place_reads(&ir, &c, &budgets);
        let depth = placed
            .reads
            .iter()
            .flat_map(|r| r.tests.iter().map(|(_, d)| *d))
            .max()
            .unwrap_or(0);
        assert_eq!(depth, n, "{placed:#?}");
        let stopped = placed
            .stops
            .iter()
            .any(|s| matches!(s, Stop::TooDeep { depth: d, .. } if *d == n));
        assert_eq!(stopped, stops, "{n}: {:?}", placed.stops);
        assert_eq!(!placed.staged.is_empty(), stops, "{n}: {:?}", placed.staged);
    }
}

/// `"r" { "c" { … "c" } }`: a chain of `n` named statements, each read
/// whole by itself.
fn named_chain(n: usize) -> (Ir, Counts) {
    let mut ops = vec![(1, named(None, "\"r\""))];
    let mut c = counts(&[(1, exact(1))]);
    for k in 1..n {
        ops.push((1 + k, named(Some(k), "\"c\"")));
        c.own.insert(1 + k, exact(2));
    }
    for k in 1..n {
        ops.push((n + k, line(k, 1 + k, Edge::ALL)));
    }
    (ir(ops), c)
}

/// D COUNTS TESTS, NOT STATEMENTS (unit D8): a chain of named statements
/// far deeper than D, each read whole by itself, is placed without a stop
/// and not staged, under the default budgets: its reads nest nothing deeper
/// than a test of one neighbour.  This is what keeps ordinary deep queries
/// unaffected by D = 8.
#[test]
fn a_chain_of_named_statements_deeper_than_d_is_not_staged() {
    for n in [9, 12, 20] {
        let (ir, c) = named_chain(n);
        let placed = place(&ir, &c);
        assert!(placed.stops.is_empty(), "{n}: {:?}", placed.stops);
        assert!(placed.staged.is_empty(), "{n}: {:?}", placed.staged);
        let depth = placed
            .reads
            .iter()
            .flat_map(|r| r.tests.iter().map(|(_, d)| *d))
            .max()
            .unwrap_or(0);
        assert!(depth < placed.budgets.depth, "{n}: {depth}");
    }
}

/// THE WALK BUDGETS: a walk counted to its budget is whole, past it cut (a
/// lower bound), and one whose count stopped below its budget is decided by
/// its fence when it runs.  At budget −1, budget, budget +1, for a walk from
/// a target and for an extent walk.
#[test]
fn a_walk_is_whole_to_its_budget_and_cut_past_it() {
    let ir = ir(vec![
        (1, named(None, "\"a\"")),
        (2, named(Some(1), "\"b\"")),
        (3, line(1, 2, Edge::EVERY_REFERENCE)),
    ]);
    let mode = |root: Value, walk: Walk, count: Count| {
        let mut c = counts(&[
            (1, if root == 1 { exact(1) } else { capped() }),
            (2, if root == 2 { exact(1) } else { capped() }),
        ]);
        c.walks.insert((3, walk), count);
        read_of(&place(&ir, &c), 3).mode
    };
    let target = Walk {
        from: End::Child,
        arm: Arm::References,
    };
    let extent = Walk {
        from: End::Parent,
        arm: Arm::References,
    };
    for (root, walk, budget) in [(2, target, 30_000), (1, extent, 500_000)] {
        assert_eq!(mode(root, walk, exact(budget - 1)), ReadMode::Whole);
        assert_eq!(mode(root, walk, exact(budget)), ReadMode::Whole);
        assert_eq!(mode(root, walk, exact(budget + 1)), ReadMode::Cut);
        assert_eq!(mode(root, walk, Count::MoreThan(budget)), ReadMode::Cut);
        assert_eq!(mode(root, walk, Count::MoreThan(999)), ReadMode::AtRunTime);
    }
    // Not counted at all: decided at run time.
    let placed = place(&ir, &counts(&[(1, exact(1)), (2, capped())]));
    assert_eq!(read_of(&placed, 3).mode, ReadMode::AtRunTime);
}

/// The budgets are injected: a smaller extent budget makes the same root
/// read cut.
#[test]
fn the_budgets_are_the_ones_given() {
    let ir = ir(vec![(1, named(None, "\"a\""))]);
    let c = counts(&[(1, exact(5))]);
    assert_eq!(read_of(&place(&ir, &c), 1).mode, ReadMode::Whole);
    for (extent, mode) in [
        (4, ReadMode::Cut),
        (5, ReadMode::Whole),
        (6, ReadMode::Whole),
    ] {
        let placed = place_reads(
            &ir,
            &c,
            &Budgets {
                extent_walk: extent,
                ..Budgets::default()
            },
        );
        assert_eq!(read_of(&placed, 1).mode, mode, "extent budget {extent}");
        assert_eq!(placed.budgets.extent_walk, extent);
    }
}

// ---- optional statements
// -------------------------------------------------------------

/// An optional statement is read after its core, from what the core kept of its
/// parent; it is never fused and never a condition.
#[test]
fn an_optional_statement_is_read_after_its_core_from_its_parent() {
    let chain = ir(vec![
        (1, named(None, "\"a\"")),
        (2, st(Some(1), Role::Optional, false)),
        (3, st(Some(2), Role::Optional, false)),
    ]);
    let placed = place(&chain, &counts(&[(1, exact(2))]));
    let first = read_of(&placed, 2);
    assert_eq!(
        (first.stage, &first.driver),
        (Stage::Optional, &Driver::Kept(1))
    );
    let second = read_of(&placed, 3);
    assert_eq!(second.driver, Driver::Kept(2));
    let at = |v| match placed.placement[&v] {
        Placement::Read(at) => at,
        _ => unreachable!(),
    };
    assert!(at(1) < at(2) && at(2) < at(3));

    // `{ "b" }`: an optional statement at top level is read from its child in
    // the core.
    let top = ir(vec![
        (1, st(None, Role::Optional, false)),
        (2, named(Some(1), "\"b\"")),
    ]);
    let placed = place(&top, &counts(&[(2, exact(1))]));
    assert_eq!(read_of(&placed, 1).driver, Driver::Kept(2));
    assert!(matches!(
        (placed.placement[&2], placed.placement[&1]),
        (Placement::Read(b), Placement::Read(l)) if b < l
    ));
}

/// An optional statement written with a type of its own (`func`), which
/// names no start.
fn typed_optional(parent: Option<Value>) -> Op {
    match st(parent, Role::Optional, false) {
        Op::Statement(s) => Op::Statement(StatementOp {
            text: "func { … }".to_string(),
            ..s
        }),
        _ => unreachable!(),
    }
}

/// The position of the read an instruction went to.
fn read_at(placed: &Placed, value: Value) -> usize {
    match placed.placement[&value] {
        Placement::Read(at) => at,
        ref other => panic!("%{value} is not read by itself: {other:?}"),
    }
}

/// AN OPTIONAL STATEMENT'S NEIGHBOUR IS THE NEXT STATEMENT TOWARD ITS CORE
/// (unit O1a).  Above the core it is its child on the path to the core, not
/// its parent: in `{ { "a" } }` the inner braces are read from `"a"`, the
/// outer from the inner; and the reads go outward, the inner first, though it
/// is written second.
#[test]
fn an_optional_statement_is_read_from_the_next_statement_toward_its_core() {
    for (query, outer, inner) in [
        (
            "{ { \"a\" } }",
            st(None, Role::Optional, false),
            st(Some(1), Role::Optional, false),
        ),
        (
            "func { func { \"a\" } }",
            typed_optional(None),
            typed_optional(Some(1)),
        ),
    ] {
        let chain = ir(vec![(1, outer), (2, inner), (3, named(Some(2), "\"a\""))]);
        let placed = place(&chain, &counts(&[(3, exact(2))]));
        assert_eq!(
            (read_of(&placed, 2).stage, &read_of(&placed, 2).driver),
            (Stage::Optional, &Driver::Kept(3)),
            "{query}: the inner one is read from \"a\""
        );
        assert_eq!(
            read_of(&placed, 1).driver,
            Driver::Kept(2),
            "{query}: the outer one is read from the inner one"
        );
        assert!(
            read_at(&placed, 3) < read_at(&placed, 2) && read_at(&placed, 2) < read_at(&placed, 1),
            "{query}: read outward from the core\n{placed:#?}"
        );
    }

    // `{ { }; { "a" } }`: the braces holding `"a"` first (next to the core),
    // then the outer braces from them, then the empty braces from the outer
    // ones, whatever the order written.
    let fan = ir(vec![
        (1, st(None, Role::Optional, false)),
        (2, st(Some(1), Role::Optional, false)),
        (3, st(Some(1), Role::Optional, false)),
        (4, named(Some(3), "\"a\"")),
    ]);
    let placed = place(&fan, &counts(&[(4, exact(1))]));
    assert_eq!(read_of(&placed, 3).driver, Driver::Kept(4));
    assert_eq!(read_of(&placed, 1).driver, Driver::Kept(3));
    assert_eq!(read_of(&placed, 2).driver, Driver::Kept(1));
    assert!(
        read_at(&placed, 3) < read_at(&placed, 1) && read_at(&placed, 1) < read_at(&placed, 2),
        "outward by distance from the core\n{placed:#?}"
    );
}

// ---- the stops ------------------------------------------------------------

/// `all where func { some func }`: the statement that reads `all`, with
/// `some func` beyond it, each with a test of its own.
fn all_with_some() -> Ir {
    all_with_some_tests(true, true)
}

/// [`all_with_some`], with or without a test of its own on each side
/// (`all { some }`: neither; `all { some func }`: the child's only).
fn all_with_some_tests(all_tests: bool, some_tests: bool) -> Ir {
    ir(vec![
        (
            1,
            Op::Statement(StatementOp {
                operands: vec![4],
                words: words(if all_tests { &["test func"] } else { &[] }, None),
                text: "all where func".to_string(),
                ..match st(None, Role::Required, false) {
                    Op::Statement(s) => s,
                    _ => unreachable!(),
                }
            }),
        ),
        (
            2,
            Op::Statement(StatementOp {
                kind: Kind::Some,
                words: words(if some_tests { &["test func"] } else { &[] }, None),
                text: "some func".to_string(),
                ..match st(Some(1), Role::Required, false) {
                    Op::Statement(s) => s,
                    _ => unreachable!(),
                }
            }),
        ),
        (3, line(1, 2, Edge::ALL)),
        (
            4,
            Op::Operand(OperandOp {
                statement: 1,
                source: Source::All,
                text: "all".to_string(),
            }),
        ),
    ])
}

/// A CORE NOTHING STARTS IS READ FROM `all` WITHIN ITS BUDGET (unit C4):
/// with no statement that names a start and none whole, the statement that
/// reads `all` is the root (`why=budgeted`); its own rows drive the core's
/// one read, to [`Budgets::all_rows`] (cut past it), and the rest of the
/// core is fused into that read as tests: nothing is staged from it.  Read
/// whole by itself (an exact count within the budget) it is whole as any
/// statement (unit E2): the root by its count, staged, the rest read from
/// its ids.
#[test]
fn a_core_nothing_else_starts_is_read_from_all() {
    let ir = all_with_some();
    for (count, mode) in [
        (None, ReadMode::AtRunTime),
        (Some(capped()), ReadMode::AtRunTime),
        (Some(Count::MoreThan(10_000)), ReadMode::Cut),
    ] {
        let c = counts(&count.map(|n| vec![(1, n)]).unwrap_or_default());
        let placed = place(&ir, &c);
        assert!(placed.stops.is_empty(), "{placed:#?}");
        assert_eq!(placed.cores[0].root, 1);
        assert_eq!(placed.cores[0].why, RootWhy::Budgeted(count));
        let root = read_of(&placed, 1);
        assert_eq!((&root.driver, root.mode), (&Driver::Own, mode));
        let at = match placed.placement[&1] {
            Placement::Read(at) => at,
            _ => unreachable!(),
        };
        assert_eq!(fused_in(&placed, 2), (at, 1), "{placed:#?}");
        assert_eq!(fused_in(&placed, 3), (at, 1), "{placed:#?}");
        assert_eq!(fused_in(&placed, 4), (at, 1), "{placed:#?}");
        assert_eq!(placed.reads.len(), 1, "{placed:#?}");
    }
    let placed = place(&ir, &counts(&[(1, exact(5))]));
    assert_eq!(
        (placed.cores[0].root, placed.cores[0].why),
        (1, RootWhy::Cheapest(Some(exact(5)))),
        "{placed:#?}"
    );
    let root = read_of(&placed, 1);
    assert_eq!((&root.driver, root.mode), (&Driver::Own, ReadMode::Whole));
    assert!(
        matches!(read_of(&placed, 3).driver, Driver::Walk { from: 1, .. }),
        "{placed:#?}"
    );
}

/// THE DRIVER OF A CORE NOTHING STARTS (unit C4): a statement with a test
/// of its own, by its count and then the order written; the statement that
/// reads `all` only when no statement wrote a test.
#[test]
fn a_core_nothing_starts_is_driven_by_a_statement_with_words() {
    // `all { some func }`: `some func` drives, uncounted.
    let placed = place(&all_with_some_tests(false, true), &counts(&[(1, capped())]));
    assert_eq!(
        (placed.cores[0].root, placed.cores[0].why),
        (2, RootWhy::Budgeted(None))
    );
    assert_eq!(read_of(&placed, 2).driver, Driver::Own);
    let at = match placed.placement[&2] {
        Placement::Read(at) => at,
        _ => unreachable!(),
    };
    assert_eq!(fused_in(&placed, 1), (at, 1), "{placed:#?}");
    // `all { some }`: nothing wrote a test, `all` drives.
    let placed = place(
        &all_with_some_tests(false, false),
        &counts(&[(1, capped())]),
    );
    assert_eq!(placed.cores[0].root, 1);
    // Both wrote one: the smaller count drives, the uncounted last.
    let placed = place(&all_with_some(), &counts(&[(1, capped()), (2, exact(7))]));
    assert_eq!(placed.cores[0].root, 2);
    let placed = place(&all_with_some(), &counts(&[(1, capped())]));
    assert_eq!(placed.cores[0].root, 1);
}

/// THE BUDGET OF A CORE NOTHING ELSE STARTS (unit C4): the root that reads
/// `all`, with none of the core whole, is cut when its read is known past
/// [`Budgets::all_rows`] and decided at run time short of it, at N−1 and N
/// rows known, under the default and under a budget given; the extent
/// budget does not decide it.
#[test]
fn a_root_that_reads_all_is_cut_past_its_budget() {
    let ir = all_with_some();
    let mode = |more_than: u64, budgets: &Budgets| {
        let placed = place_reads(&ir, &counts(&[(1, Count::MoreThan(more_than))]), budgets);
        assert!(
            matches!(placed.cores[0].why, RootWhy::Budgeted(_)),
            "{placed:#?}"
        );
        read_of(&placed, 1).mode
    };
    let default = Budgets::default();
    assert_eq!(default.all_rows, 10_000);
    for (n, want) in [(9_999, ReadMode::AtRunTime), (10_000, ReadMode::Cut)] {
        assert_eq!(mode(n, &default), want, "more than {n}");
    }
    let small = Budgets {
        all_rows: 4,
        ..Budgets::default()
    };
    for (n, want) in [(3, ReadMode::AtRunTime), (4, ReadMode::Cut)] {
        assert_eq!(mode(n, &small), want, "more than {n}");
    }
    let small_extent = Budgets {
        extent_walk: 4,
        ..Budgets::default()
    };
    assert_eq!(mode(5, &small_extent), ReadMode::AtRunTime);
}

/// `all where func { "b" }` (`reads_all`: the statement reads `all`), or
/// its twin `w { "b" }` whose first statement reads its own words.
fn all_with_a_name(reads_all: bool) -> Ir {
    let mut ops = vec![
        (
            1,
            Op::Statement(StatementOp {
                operands: if reads_all { vec![4] } else { Vec::new() },
                text: "all where func".to_string(),
                ..match st(None, Role::Required, false) {
                    Op::Statement(s) => s,
                    _ => unreachable!(),
                }
            }),
        ),
        (2, named(Some(1), "\"b\"")),
        (3, line(1, 2, Edge::ALL)),
    ];
    if reads_all {
        ops.push((
            4,
            Op::Operand(OperandOp {
                statement: 1,
                source: Source::All,
                text: "all".to_string(),
            }),
        ));
    }
    ir(ops)
}

/// The placement of a core with its operands left out: who roots it and
/// why, and each read's statement, driver, bound values, mode and tests.
fn without_operands(placed: &Placed, operands: &[Value]) -> String {
    let reads: Vec<String> = placed
        .reads
        .iter()
        .map(|r| {
            let tests: Vec<&(Value, usize)> = r
                .tests
                .iter()
                .filter(|(v, _)| !operands.contains(v))
                .collect();
            format!(
                "%{} {:?} {:?} {:?} {:?} {:?}",
                r.of, r.stage, r.driver, r.bound, r.mode, tests
            )
        })
        .collect();
    let cores: Vec<String> = placed
        .cores
        .iter()
        .map(|c| format!("{:?} root={} {:?}", c.statements, c.root, c.why))
        .collect();
    format!("{cores:?}\n{reads:#?}")
}

/// `all` IS A SOURCE LIKE ANY OTHER (unit E2): a statement that reads `all`
/// whose own read came back whole is whole, exactly as one that reads its
/// own words: it may be the root (its count the smallest), it is read by
/// itself and handed on as ids, and the placement is that of its twin
/// without `all`.
#[test]
fn a_whole_statement_that_reads_all_is_placed_as_any_whole_statement() {
    for (all, b, root) in [(3, 5, 1), (5, 3, 2)] {
        let c = counts(&[(1, exact(all)), (2, exact(b))]);
        let placed = place(&all_with_a_name(true), &c);
        let twin = place(&all_with_a_name(false), &c);
        assert_eq!(
            without_operands(&placed, &[4]),
            without_operands(&twin, &[]),
            "{placed:#?}"
        );
        assert_eq!(
            (placed.cores[0].root, placed.cores[0].why),
            (root, RootWhy::Cheapest(Some(exact(all.min(b))))),
            "{placed:#?}"
        );
        let own = read_of(&placed, 1);
        assert_eq!((&own.driver, own.mode), (&Driver::Own, ReadMode::Whole));
        let walk = read_of(&placed, 3);
        let other = if root == 1 { 2 } else { 1 };
        assert!(
            matches!(walk.driver, Driver::Walk { from, .. } if from == root),
            "{walk:?}"
        );
        assert_eq!(
            walk.bound,
            vec![Bound {
                value: other,
                fenced: true
            }],
            "{placed:#?}"
        );
    }
}

/// A statement that reads `all` whose own read was cut is known over and
/// fused, as any cut statement is (unit E2): it never roots a core ahead
/// of a whole statement, and with nothing whole it does not drive where a
/// statement that names a start can.
#[test]
fn a_cut_statement_that_reads_all_is_fused_and_never_drives_ahead_of_a_whole_one() {
    let ir = all_with_a_name(true);
    let placed = place(&ir, &counts(&[(1, capped()), (2, exact(5))]));
    assert_eq!(
        (placed.cores[0].root, placed.cores[0].why),
        (2, RootWhy::Cheapest(Some(exact(5)))),
        "{placed:#?}"
    );
    let at = match placed.placement[&3] {
        Placement::Read(at) => at,
        other => panic!("{other:?}"),
    };
    assert_eq!(fused_in(&placed, 1), (at, 1), "{placed:#?}");
    // Nothing whole: the statement that names a start drives, as before.
    let placed = place(&ir, &counts(&[(1, capped()), (2, capped())]));
    assert_eq!(
        (placed.cores[0].root, placed.cores[0].why),
        (2, RootWhy::First),
        "{placed:#?}"
    );
    assert_eq!(fused_in(&placed, 1).1, 1, "{placed:#?}");
    // Not counted at all: neither whole, the name drives.
    let placed = place(&ir, &counts(&[(2, exact(5))]));
    assert_eq!(placed.cores[0].root, 2, "{placed:#?}");
}

/// A UNION WITH `all` IS `all` (unit X2), also to the driver of its core:
/// `@x "a"; all union #x { some func }` with nothing whole names no start,
/// though `#x` would, and is driven by `some func` within the core's budget
/// (unit C4), as `all { some func }` is; the union does not drive from its
/// label's rows.
#[test]
fn a_union_with_all_names_no_start() {
    let ir = ir(vec![
        (
            1,
            Op::Statement(StatementOp {
                operands: vec![4, 5],
                // A union with `all` reads `all`.
                words: words(&[], None),
                text: "all union #x".to_string(),
                ..match st(None, Role::Required, false) {
                    Op::Statement(s) => s,
                    _ => unreachable!(),
                }
            }),
        ),
        (
            2,
            Op::Statement(StatementOp {
                kind: Kind::Some,
                words: words(&["test func"], None),
                text: "some func".to_string(),
                ..match st(Some(1), Role::Required, false) {
                    Op::Statement(s) => s,
                    _ => unreachable!(),
                }
            }),
        ),
        (3, line(1, 2, Edge::ALL)),
        (
            4,
            Op::Operand(OperandOp {
                statement: 1,
                source: Source::All,
                text: "all".to_string(),
            }),
        ),
        (
            5,
            Op::Operand(OperandOp {
                statement: 1,
                source: Source::Label { provider: None },
                text: "#x".to_string(),
            }),
        ),
    ]);
    for c in [Counts::default(), counts(&[(1, capped())])] {
        let placed = place(&ir, &c);
        assert_eq!(
            (placed.cores[0].root, placed.cores[0].why),
            (2, RootWhy::Budgeted(None)),
            "{placed:#?}"
        );
        assert_eq!(fused_in(&placed, 1).1, 1, "{placed:#?}");
    }
}

/// The core of `query` that holds the statement written `text`, placed with
/// the probe of the statement that reads `all` (its first) cut, as on every
/// project of dev; and the estimator's smallest of its statements.
fn budgeted_core(query: &str, text: &str) -> (Ir, place::CorePlan, Option<Value>) {
    let ir = ir_of(query);
    let at = |text: &str| {
        let found = ir.statements().find(|(_, s)| s.text == text);
        found.unwrap_or_else(|| panic!("`{text}` in {ir:#?}")).0
    };
    let v = at(text);
    let tree = ir.statement(v).unwrap().tree;
    let first = ir.statements().find(|(_, s)| s.tree == tree).unwrap().0;
    let c = counts(&[(first, capped())]);
    let placed = place(&ir, &c);
    let core = placed
        .cores
        .iter()
        .find(|c| c.statements.contains(&v))
        .cloned()
        .unwrap_or_else(|| panic!("{placed:#?}"));
    let budgets = Budgets::default();
    let asks: Vec<estimate::Ask> = core
        .statements
        .iter()
        .map(|&v| estimate::Ask::Budgeted(v))
        .collect();
    let smallest = match estimate::Estimator::new(&ir, &c, &budgets, None).smallest(&asks) {
        Some(estimate::Ask::Budgeted(v)) => Some(v),
        _ => None,
    };
    (ir, core, smallest)
}

/// THE DRIVER OF A CORE NOTHING STARTS IS THE ESTIMATOR'S SMALLEST (unit
/// E3): rule 11's choice (unit C4) is the outcome of law 2, on the shapes of
/// C4 and E2, parsed: `some func` is no larger than `all`, a cut probe and
/// no count tie, and the rest go to the first written.  Pins the drivers
/// C4 chose.
#[test]
fn the_driver_of_a_core_nothing_starts_is_the_estimators_smallest() {
    for (query, driver) in [
        ("all { some func }", "some func"),
        ("all { some }", "all { … }"),
        ("all where file { some func }", "all where file { … }"),
        ("all { some func { some data } }", "some func { … }"),
        ("context project(\"p\"); all { some func }", "some func"),
        ("@x \"a\"; all union #x { some func }", "some func"),
    ] {
        let (ir, core, smallest) = budgeted_core(query, driver);
        assert!(
            matches!(core.why, RootWhy::Budgeted(_)),
            "{query}: {core:?}"
        );
        assert_eq!(
            ir.statement(core.root).unwrap().text,
            driver,
            "{query}: {core:?}"
        );
        assert_eq!(smallest, Some(core.root), "{query}");
    }
}

/// LAW 2 READS A `context` LINE'S TEST AS ANY TEST (unit E3): `some` under
/// `context func` is no larger than `all`, so it drives, as `some func`
/// does.  Rule 11 (unit C4) asked for a test written on the statement
/// itself and drove this core from `all` (on dev's kernel: no row).
#[test]
fn a_test_of_the_block_makes_a_statement_no_larger_than_all() {
    let (ir, core, smallest) = budgeted_core("all {\n  context func\n  some\n}", "some");
    assert_eq!(ir.statement(core.root).unwrap().text, "some", "{core:?}");
    assert_eq!(smallest, Some(core.root));
}

/// A CUT UNDER MORE CONDITIONS PROVES THE CUT UNDER FEWER (unit E3, law 2),
/// and reaches the read: in `all { some }` the two statements have the same
/// words, so a count of `some` past the budget of a core nothing starts
/// makes the read of `all`, which nothing counted, known past it: cut.
/// Before E3 an uncounted driver was decided at run time.
#[test]
fn a_cut_of_the_same_words_makes_the_driver_known_over() {
    let ir = all_with_some_tests(false, false);
    let placed = place(&ir, &counts(&[(2, Count::MoreThan(10_000))]));
    assert_eq!(placed.cores[0].root, 1, "{placed:#?}");
    assert_eq!(read_of(&placed, 1).mode, ReadMode::Cut, "{placed:#?}");
    // Below the budget it proves nothing past it.
    let placed = place(&ir, &counts(&[(2, Count::MoreThan(9_999))]));
    assert_eq!(read_of(&placed, 1).mode, ReadMode::AtRunTime, "{placed:#?}");
    // A cut of a statement with fewer conditions proves nothing of one with
    // more: `all { some func }` with `all` past the budget leaves `some
    // func`, the driver, to run time.
    let placed = place(
        &all_with_some_tests(false, true),
        &counts(&[(1, Count::MoreThan(10_000))]),
    );
    assert_eq!(placed.cores[0].root, 2, "{placed:#?}");
    assert_eq!(read_of(&placed, 2).mode, ReadMode::AtRunTime, "{placed:#?}");
}

/// The budget stops name the statement the read is for and the budget.
#[test]
fn a_budget_stop_says_which_budget() {
    let (ir, c) = wide(24, 0);
    let placed = place(&ir, &c);
    let stop = placed
        .stops
        .iter()
        .find(|s| matches!(s, Stop::TooManyTests { .. }))
        .expect("a stop");
    assert_eq!(
        stop.line(&placed.budgets),
        format!("stop %{} why=tests tests=49 budget=48", stop.statement())
    );
    let (ir, c) = deep(9);
    let placed = place_reads(
        &ir,
        &c,
        &Budgets {
            tests: 100,
            ..Budgets::default()
        },
    );
    let stop = placed
        .stops
        .iter()
        .find(|s| matches!(s, Stop::TooDeep { .. }))
        .expect("a stop");
    assert_eq!(
        stop.line(&placed.budgets),
        format!("stop %{} why=depth depth=9 budget=8", stop.statement())
    );
}

/// The placement is a function of its inputs: the same IR and counts place
/// the same plan.
#[test]
fn the_placement_is_a_function_of_its_inputs() {
    let (ir, c) = wide(5, 2);
    assert_eq!(place(&ir, &c), place(&ir, &c));
}

// ---- the root by the count reads (unit A4d) -------------------------------

/// `"p" { some { "c" } }`: two statements read whole around one that is not.
fn around_some() -> Ir {
    let some = Op::Statement(StatementOp {
        kind: Kind::Some,
        ..match st(Some(1), Role::Required, false) {
            Op::Statement(s) => s,
            _ => unreachable!(),
        }
    });
    ir(vec![
        (1, named(None, "\"p\"")),
        (2, some),
        (3, named(Some(2), "\"c\"")),
        (4, line(1, 2, Edge::ALL)),
        (5, line(2, 3, Edge::ALL)),
    ])
}

const FROM_C_REFS: Walk = Walk {
    from: End::Child,
    arm: Arm::References,
};
const FROM_C_HAS: Walk = Walk {
    from: End::Child,
    arm: Arm::Containment,
};
const FROM_P_REFS: Walk = Walk {
    from: End::Parent,
    arm: Arm::References,
};
const FROM_P_HAS: Walk = Walk {
    from: End::Parent,
    arm: Arm::Containment,
};

/// Wave 0 of `around_some` (`p` 150 instances, `c` 4) and the walks counted.
fn with_walks(walks: &[((Value, Walk), Count)]) -> Counts {
    let mut c = counts(&[(1, exact(150)), (3, exact(4))]);
    c.walks.extend(walks.iter().copied());
    c
}

// ---- of alternative drivers, the cheapest drives (unit E4) ---------------

/// The alternatives of `around_some`'s one core, as the estimator is asked
/// of them, and the estimator over these facts.
fn alternatives(c: &Counts) -> Vec<(Value, Vec<estimate::Ask>)> {
    let choices = place::root_choices(&around_some(), c, &Budgets::default());
    assert_eq!(choices.len(), 1, "{choices:#?}");
    choices[0].alternatives.clone()
}

fn walk(from: Value, line: Value, walk: Walk) -> estimate::Ask {
    estimate::Ask::Walk { from, line, walk }
}

/// What the estimator names to count over `around_some`'s alternatives.
fn to_measure(c: &Counts) -> Vec<(estimate::Ask, u64)> {
    let ir = around_some();
    let b = Budgets::default();
    let alts = alternatives(c);
    let asks: Vec<&[estimate::Ask]> = alts.iter().map(|(_, a)| a.as_slice()).collect();
    estimate::Estimator::new(&ir, c, &b, None).to_measure(&asks)
}

/// THE ALTERNATIVE ROOTS OF A CORE: every statement it can be read from, in
/// number order, each the asks of the read rooted there: its own rows, then
/// its walks to statements not in hand (from `p` along its line: references
/// in `p`, what `p` holds; from `c`: references to `c`, what holds `c`).
#[test]
fn the_alternatives_of_a_core_are_its_roots_with_their_walks() {
    use estimate::Ask::Own;
    assert_eq!(
        alternatives(&with_walks(&[])),
        vec![
            (
                1,
                vec![Own(1), walk(1, 4, FROM_P_REFS), walk(1, 4, FROM_P_HAS)]
            ),
            (
                3,
                vec![Own(3), walk(3, 5, FROM_C_REFS), walk(3, 5, FROM_C_HAS)]
            ),
        ]
    );
    // A cut statement that names a start is an alternative too, of which
    // nothing is known; it walks nothing of its own.
    let c = counts(&[(1, exact(150)), (3, capped())]);
    assert_eq!(
        alternatives(&c),
        vec![
            (
                1,
                vec![Own(1), walk(1, 4, FROM_P_REFS), walk(1, 4, FROM_P_HAS)]
            ),
            (3, vec![Own(3)]),
        ]
    );
}

fn ir_pair() -> Ir {
    ir(vec![
        (1, named(None, "\"a\"")),
        (2, named(Some(1), "\"b\"")),
        (3, line(1, 2, Edge::ALL)),
    ])
}

/// TO_MEASURE, THE DOUBTS OF A4d AS ITS CASE: nothing is counted where one
/// statement alone is whole (the other alternative no count can make
/// known) or where the alternatives walk nothing (a line between two whole
/// statements); with two whole ones that walk differently, the cheapest by
/// the guesses first, to their budgets: `c` (4 rows, 4 of 30,000 and 4 of
/// 500,000) before `p` (150 rows of 500,000, twice).
#[test]
fn to_measure_counts_where_two_whole_alternatives_walk_differently() {
    assert!(to_measure(&counts(&[(1, exact(150))])).is_empty());
    assert!(to_measure(&counts(&[(1, exact(150)), (3, capped())])).is_empty());
    let pair = ir_pair();
    let c = counts(&[(1, exact(5)), (2, exact(2))]);
    let b = Budgets::default();
    let choices = place::root_choices(&pair, &c, &b);
    let asks: Vec<&[estimate::Ask]> = choices[0]
        .alternatives
        .iter()
        .map(|(_, a)| a.as_slice())
        .collect();
    assert!(estimate::Estimator::new(&pair, &c, &b, None)
        .to_measure(&asks)
        .is_empty());
    assert_eq!(
        to_measure(&with_walks(&[])),
        vec![
            (walk(3, 5, FROM_C_REFS), 30_000),
            (walk(3, 5, FROM_C_HAS), 500_000)
        ]
    );
}

/// A4d, `dir("/linux/mm") { some func { "kfree" } }`: the guesses pick
/// `"kfree"`, whose references are then counted past their 30,000; known
/// cut, it is out, the directory is the one alternative left and drives
/// with nothing more counted (its walks decided at run time); counted, the
/// same root, its read whole by its counts.  Guesses alone would have
/// picked `"kfree"` and cut the read: the alternatives are counted.
#[test]
fn a4d_the_core_is_counted_and_read_from_the_directory() {
    assert_eq!(place(&around_some(), &with_walks(&[])).cores[0].root, 3);
    let past = with_walks(&[
        ((5, FROM_C_REFS), Count::MoreThan(30_000)),
        ((5, FROM_C_HAS), exact(8)),
    ]);
    assert!(to_measure(&past).is_empty());
    let placed = place(&around_some(), &past);
    assert_eq!(placed.cores[0].root, 1);
    assert_eq!(read_of(&placed, 4).mode, ReadMode::AtRunTime);
    let counted = with_walks(&[
        ((5, FROM_C_REFS), Count::MoreThan(30_000)),
        ((5, FROM_C_HAS), exact(8)),
        ((4, FROM_P_REFS), exact(102_833)),
        ((4, FROM_P_HAS), exact(13_931)),
    ]);
    assert!(to_measure(&counted).is_empty());
    let placed = place(&around_some(), &counted);
    assert_eq!(placed.cores[0].root, 1);
    assert_eq!(placed.cores[0].why, RootWhy::Cheapest(Some(exact(150))));
    assert_eq!(read_of(&placed, 4).mode, ReadMode::Whole);
    assert!(matches!(read_of(&placed, 3).driver, Driver::Own));
}

/// A4e, kubernetes' `"Run" { func { "Errorf" } }`, WITHOUT THE FACTOR: once
/// `"Errorf"` is measured (18,252 of 30,000 and 197 of 500,000: 304,401 of
/// 500,000 with its own 4), `"Run"`'s walks are counted one at a time only
/// as far as it could still be cheaper (its own 150 counted in, a tie to
/// it, the lower number): 304,251, then what is left; measured, it drives.
#[test]
fn a4e_a_later_alternative_is_counted_only_as_far_as_it_could_still_win() {
    let errorf = [
        ((5, FROM_C_REFS), exact(18_252)),
        ((5, FROM_C_HAS), exact(197)),
    ];
    assert_eq!(
        to_measure(&with_walks(&errorf)),
        vec![(walk(1, 4, FROM_P_REFS), 304_251)]
    );
    let refs = [errorf[0], errorf[1], ((4, FROM_P_REFS), exact(3_370))];
    assert_eq!(
        to_measure(&with_walks(&refs)),
        vec![(walk(1, 4, FROM_P_HAS), 304_251 - 3_370)]
    );
    // Past its bound it cannot win: nothing more is counted, the first
    // measured one drives.
    let past = [
        errorf[0],
        errorf[1],
        ((4, FROM_P_REFS), Count::MoreThan(304_251)),
    ];
    assert!(to_measure(&with_walks(&past)).is_empty());
    assert_eq!(place(&around_some(), &with_walks(&past)).cores[0].root, 3);
    let all = [
        errorf[0],
        errorf[1],
        ((4, FROM_P_REFS), exact(3_370)),
        ((4, FROM_P_HAS), exact(163)),
    ];
    assert!(to_measure(&with_walks(&all)).is_empty());
    let run = place(&around_some(), &with_walks(&all));
    assert_eq!(run.cores[0].root, 1);
    assert_eq!(run.cores[0].why, RootWhy::Cheapest(Some(exact(150))));
    // At its bound exactly it ties and wins by number; one more, not.
    let at = |n: u64| {
        place(
            &around_some(),
            &with_walks(&[
                errorf[0],
                errorf[1],
                ((4, FROM_P_REFS), exact(n)),
                ((4, FROM_P_HAS), exact(0)),
            ]),
        )
        .cores[0]
            .root
    };
    assert_eq!(at(304_251), 1);
    assert_eq!(at(304_252), 3);
}

/// The share decides, not the rows (A4e's second core): the kernel's
/// `file("/linux/kernel/sched/core.c") { has func { "schedule" } }`, from
/// `"schedule"` 556 of 30,000 and 44 of 500,000, from the file 920 of
/// 500,000: the file, with more rows walked.
#[test]
fn the_share_decides_not_the_rows() {
    let placed = place(
        &around_some(),
        &with_walks(&[
            ((5, FROM_C_REFS), exact(556)),
            ((5, FROM_C_HAS), exact(44)),
            ((4, FROM_P_REFS), exact(0)),
            ((4, FROM_P_HAS), exact(920)),
        ]),
    );
    assert_eq!(placed.cores[0].root, 1);
}

/// NO FACTOR: a near tie moves on any difference of work, and an exact tie
/// goes to the lower number (rule 8, A4e's factor 4, is gone).
#[test]
fn a_near_tie_moves_and_an_exact_tie_goes_to_the_lower_number() {
    let root = |c_refs: u64, c_has: u64, p_refs: u64| {
        place(
            &around_some(),
            &with_walks(&[
                ((5, FROM_C_REFS), exact(c_refs)),
                ((5, FROM_C_HAS), exact(c_has)),
                ((4, FROM_P_REFS), exact(p_refs)),
                ((4, FROM_P_HAS), exact(0)),
            ]),
        )
        .cores[0]
            .root
    };
    // `c`: 4 + 50,000 of 500,000 in all; `p`: 150 + its references.
    assert_eq!(root(3_000, 0, 49_855), 3, "c a little cheaper");
    assert_eq!(root(3_000, 0, 49_853), 1, "p a little cheaper");
    assert_eq!(root(3_000, 0, 49_854), 1, "a tie: the lower number");
    assert_eq!(root(3_000, 146, 50_000), 1, "a tie: the lower number");
    // As large by their own counts and their walks, whatever order the
    // counts were found in: the lower number.
    let tied = [
        ((5, FROM_C_REFS), exact(3_000)),
        ((5, FROM_C_HAS), exact(0)),
        ((4, FROM_P_REFS), exact(50_000)),
        ((4, FROM_P_HAS), exact(0)),
    ];
    for order in [[0, 1, 2, 3], [3, 2, 1, 0], [2, 0, 3, 1]] {
        let mut c = counts(&[(1, exact(4)), (3, exact(4))]);
        c.walks.extend(order.iter().map(|&i| tied[i]));
        assert_eq!(place(&around_some(), &c).cores[0].root, 1, "{order:?}");
    }
}

/// Every alternative past a budget: the one that works the least at its
/// least (the cut read is a lower bound either way).
#[test]
fn of_alternatives_all_past_a_budget_the_least_drives() {
    let both = with_walks(&[
        ((5, FROM_C_REFS), Count::MoreThan(30_000)),
        ((5, FROM_C_HAS), exact(8)),
        ((4, FROM_P_REFS), Count::MoreThan(500_000)),
        ((4, FROM_P_HAS), exact(46_506)),
    ]);
    assert!(to_measure(&both).is_empty());
    let placed = place(&around_some(), &both);
    assert_eq!(placed.cores[0].root, 3);
    assert_eq!(placed.cores[0].why, RootWhy::Cheapest(Some(exact(4))));
}

// ---- a core too big for one read is read in stages (unit G1a) ---------

/// `"a" { %2 { "b" } }`, %2 naming nothing: the chain of three, its two
/// ends read whole.
fn chain_of_three() -> Ir {
    ir(vec![
        (1, named(None, "\"a\"")),
        (2, st(Some(1), Role::Required, false)),
        (3, named(Some(2), "\"b\"")),
        (4, line(1, 2, Edge::ALL)),
        (5, line(2, 3, Edge::ALL)),
    ])
}

fn tightest() -> Budgets {
    Budgets {
        tests: 1,
        depth: 1,
        ..Budgets::default()
    }
}

fn round_of(placed: &Placed) -> Option<&place::Round> {
    placed.staged.first().map(|s| &s.round)
}

/// A core whose one read stops places its next round: the statement next
/// to a whole one is read by itself, walked to from the smaller of its whole
/// neighbours (ties to the first written), bound by the other.  Under the
/// default budgets the same core is not staged.
#[test]
fn a_stopped_core_places_a_round_of_stage_reads() {
    let ir = chain_of_three();
    let c = counts(&[(1, exact(1)), (3, exact(1))]);
    assert!(place(&ir, &c).staged.is_empty());
    let placed = place_reads(&ir, &c, &tightest());
    assert!(!placed.stops.is_empty(), "{placed:#?}");
    let Some(place::Round::Read(reads)) = round_of(&placed) else {
        panic!("{placed:#?}");
    };
    assert_eq!(reads.len(), 1, "{reads:#?}");
    let read = &reads[0];
    assert_eq!((read.of, read.stage), (2, Stage::Staged));
    assert!(
        matches!(read.driver, Driver::Walk { from: 1, .. }),
        "{read:#?}"
    );
    assert_eq!(
        read.bound,
        vec![Bound {
            value: 3,
            fenced: true
        }]
    );
}

/// A stage that was whole makes its statement whole: every statement is
/// then whole and the core is placed once, within the budgets.
#[test]
fn once_every_statement_is_whole_the_core_is_read_once() {
    let ir = chain_of_three();
    let mut c = counts(&[(1, exact(1)), (2, exact(2)), (3, exact(1))]);
    c.stages.insert(2, StageCount::Whole);
    let placed = place_reads(&ir, &c, &tightest());
    assert!(placed.staged.is_empty(), "{placed:#?}");
    assert!(placed.stops.is_empty(), "{placed:#?}");
}

/// A cut stage is not read again on the same inputs: with nothing more to
/// read, it is handed on cut, and a handed-on statement is bound as ids, so
/// the core is then read once.
#[test]
fn a_cut_stage_is_handed_on_and_bound() {
    let ir = chain_of_three();
    let mut c = counts(&[(1, exact(1)), (2, Count::MoreThan(3)), (3, exact(1))]);
    c.stages.insert(
        2,
        StageCount::Cut {
            from: [1, 3].into_iter().collect(),
            ring: None,
        },
    );
    let placed = place_reads(&ir, &c, &tightest());
    assert_eq!(round_of(&placed), Some(&place::Round::Hand(vec![2])));
    c.stages.insert(2, StageCount::Handed);
    let placed = place_reads(&ir, &c, &tightest());
    assert!(placed.staged.is_empty(), "{placed:#?}");
    assert!(placed.stops.is_empty(), "{placed:#?}");
}

/// A cut stage read from one whole neighbour is read again once the other
/// is whole too.
#[test]
fn a_cut_stage_is_read_again_when_a_further_neighbour_is_whole() {
    let ir = chain_of_three();
    let mut c = counts(&[(1, exact(1)), (2, Count::MoreThan(3)), (3, exact(1))]);
    c.stages.insert(
        2,
        StageCount::Cut {
            from: [1].into_iter().collect(),
            ring: None,
        },
    );
    let placed = place_reads(&ir, &c, &tightest());
    let Some(place::Round::Read(reads)) = round_of(&placed) else {
        panic!("{placed:#?}");
    };
    assert_eq!(reads[0].of, 2);
}

/// Nothing of the core read whole: its root is read by itself first.
#[test]
fn a_core_with_nothing_whole_starts_from_its_root_alone() {
    let ir = chain_of_three();
    let c = counts(&[(1, capped()), (3, capped())]);
    let placed = place_reads(&ir, &c, &tightest());
    let Some(place::Round::Read(reads)) = round_of(&placed) else {
        panic!("{placed:#?}");
    };
    assert_eq!(reads.len(), 1);
    assert_eq!((reads[0].of, &reads[0].driver), (1, &Driver::Own));
}

/// RULE 18 UNDER UNIT E4: a stage is walked to from the neighbour whose
/// walk is cheapest.  The repair stage of a long chain (dev, unit E6: the
/// 10-level chain's `%8` between `%7`, 30 rows above it, and `%9`, 18 rows
/// below): from above, two extent walks (60 of 500,000), against the
/// references to `%9` (18 of 30,000 and 18 of 500,000): from above, where
/// the smallest neighbour by its own count was below.
#[test]
fn the_repair_stage_of_a_long_chain_is_walked_from_its_cheaper_neighbour() {
    let ir = chain_of_three();
    let c = counts(&[(1, exact(30)), (3, exact(18))]);
    let placed = place_reads(&ir, &c, &tightest());
    let Some(place::Round::Read(reads)) = round_of(&placed) else {
        panic!("{placed:#?}");
    };
    assert!(
        matches!(reads[0].driver, Driver::Walk { from: 1, .. }),
        "{reads:#?}"
    );
    assert_eq!(
        reads[0].bound,
        vec![Bound {
            value: 3,
            fenced: true
        }]
    );
    // Far fewer rows below: from below.
    let c = counts(&[(1, exact(30)), (3, exact(1))]);
    let placed = place_reads(&ir, &c, &tightest());
    let Some(place::Round::Read(reads)) = round_of(&placed) else {
        panic!("{placed:#?}");
    };
    assert!(
        matches!(reads[0].driver, Driver::Walk { from: 3, .. }),
        "{reads:#?}"
    );
}

/// Walks of one kind (a parent bound by its named children): the smallest
/// child, a tie to the lower number, as the rule of the smallest count did.
#[test]
fn a_stage_bound_by_its_children_is_walked_from_the_smallest() {
    let ir = ir(vec![
        (1, st(None, Role::Required, false)),
        (2, named(Some(1), "\"a\"")),
        (3, named(Some(1), "\"b\"")),
        (4, line(1, 2, Edge::ALL)),
        (5, line(1, 3, Edge::ALL)),
    ]);
    for (a, b, from) in [(9, 4, 3), (4, 9, 2), (4, 4, 2)] {
        let c = counts(&[(2, exact(a)), (3, exact(b))]);
        let placed = place_reads(&ir, &c, &tightest());
        let Some(place::Round::Read(reads)) = round_of(&placed) else {
            panic!("{placed:#?}");
        };
        assert_eq!(reads[0].of, 1);
        assert!(
            matches!(reads[0].driver, Driver::Walk { from: f, .. } if f == from),
            "{a} {b}: {reads:#?}"
        );
    }
}

/// RULE 24 UNDER UNIT E4: a statement next only to statements handed on
/// is walked to from the one whose walk is cheapest, each seeded by the
/// rows it was handed on with.
#[test]
fn a_stage_from_statements_handed_on_is_walked_from_the_cheaper() {
    let ir = chain_of_three();
    for (above, below, from) in [(40, 7, 1), (400, 7, 3)] {
        let mut c = counts(&[(1, Count::MoreThan(above)), (3, Count::MoreThan(below))]);
        c.stages.insert(1, StageCount::Handed);
        c.stages.insert(3, StageCount::Handed);
        let placed = place_reads(&ir, &c, &tightest());
        let Some(place::Round::Read(reads)) = round_of(&placed) else {
            panic!("{placed:#?}");
        };
        assert_eq!(reads[0].of, 2);
        assert!(
            matches!(reads[0].driver, Driver::Walk { from: f, .. } if f == from),
            "{above} {below}: {reads:#?}"
        );
        assert_eq!(reads[0].mode, ReadMode::Cut);
    }
}

/// RULE 10 UNDER UNIT E4: once every statement is whole or handed on, the
/// core's read is rooted where it works the least, a statement handed on
/// read from the rows it was handed with; a read from one handed on is
/// known cut, so a whole one roots it first, however large.
#[test]
fn the_pass_back_is_rooted_where_it_works_the_least() {
    let ir = chain_of_three();
    let mut c = counts(&[
        (1, Count::MoreThan(40)),
        (2, Count::MoreThan(3)),
        (3, Count::MoreThan(9)),
    ]);
    for v in [1, 2, 3] {
        c.stages.insert(v, StageCount::Handed);
    }
    let placed = place_reads(&ir, &c, &tightest());
    assert!(placed.staged.is_empty(), "{placed:#?}");
    assert_eq!(
        (placed.cores[0].root, placed.cores[0].why),
        (2, RootWhy::Cheapest(Some(Count::MoreThan(3))))
    );
    let mut c = counts(&[(1, exact(50)), (2, Count::MoreThan(3)), (3, exact(9))]);
    c.stages.insert(2, StageCount::Handed);
    let placed = place_reads(&ir, &c, &tightest());
    assert_eq!(
        (placed.cores[0].root, placed.cores[0].why),
        (3, RootWhy::Cheapest(Some(exact(9)))),
        "{placed:#?}"
    );
}

// ---- reads are made cheapest first (unit E5) ----------------------------

/// `"a" { %2 { %3 { "b" } } }`: two unnamed levels between two names.
fn chain_of_four() -> Ir {
    ir(vec![
        (1, named(None, "\"a\"")),
        (2, st(Some(1), Role::Required, false)),
        (3, st(Some(2), Role::Required, false)),
        (4, named(Some(3), "\"b\"")),
        (5, line(1, 2, Edge::ALL)),
        (6, line(2, 3, Edge::ALL)),
        (7, line(3, 4, Edge::ALL)),
    ])
}

fn reads_of(placed: &Placed) -> Vec<(Value, Value)> {
    let Some(place::Round::Read(reads)) = round_of(placed) else {
        panic!("a round of reads: {placed:#?}");
    };
    reads
        .iter()
        .map(|r| match r.driver {
            Driver::Walk { from, .. } => (r.of, from),
            _ => (r.of, r.of),
        })
        .collect()
}

/// A CHAIN WITH A HUB AT ONE END READS THE HUB SIDE LAST, OR NOT AT ALL:
/// of the two statements next to a whole one, only the cheaper is read
/// (from "a", two extent walks of 2 rows, against the references to "b"'s
/// 55 rows); once it is whole, the statement left is next to two whole
/// ones and is walked to from the cheaper of them, "b" bound as ids: no
/// read ever walks from "b" alone.
#[test]
fn a_chain_with_a_hub_at_one_end_reads_the_hub_side_last_or_not_at_all() {
    let ir = chain_of_four();
    let mut c = counts(&[(1, exact(2)), (4, exact(55))]);
    assert_eq!(reads_of(&place_reads(&ir, &c, &tightest())), vec![(2, 1)]);
    c.own.insert(2, exact(7));
    c.stages.insert(2, StageCount::Whole);
    let placed = place_reads(&ir, &c, &tightest());
    assert_eq!(reads_of(&placed), vec![(3, 2)]);
    let Some(place::Round::Read(reads)) = round_of(&placed) else {
        unreachable!()
    };
    assert_eq!(
        reads[0].bound,
        vec![Bound {
            value: 4,
            fenced: true
        }]
    );
}

/// THE ORDER IS A FUNCTION OF THE ESTIMATES AND THE FACTS: the end whose
/// walk is guessed cheaper is read first, whichever it is; what a finished
/// read walked, fed back as the count of its walk, outweighs a guess (the
/// walk from "b" measured at 5,133 references: from "a" again, however many
/// rows "a" has); a tie goes to the lower number.
#[test]
fn the_order_is_a_function_of_the_estimates_and_the_facts() {
    let ir = chain_of_four();
    // "a" 500 rows: 1,000 of 500,000 against 2 of 30,000 and 2 of 500,000.
    let c = counts(&[(1, exact(500)), (4, exact(2))]);
    assert_eq!(reads_of(&place_reads(&ir, &c, &tightest())), vec![(3, 4)]);
    let mut fed = c.clone();
    fed.walks.insert((7, FROM_C_REFS), exact(5_133));
    fed.walks.insert((7, FROM_C_HAS), exact(4));
    assert_eq!(reads_of(&place_reads(&ir, &fed, &tightest())), vec![(2, 1)]);
    // A tie: "a" { %2 { %3 } ; %4 { %5 } }, both read from "a" by the same
    // walks: the lower number.
    let ir = crate::plan::tests::ir(vec![
        (1, named(None, "\"a\"")),
        (2, st(Some(1), Role::Required, false)),
        (3, st(Some(2), Role::Required, false)),
        (4, st(Some(1), Role::Required, false)),
        (5, st(Some(4), Role::Required, false)),
        (6, line(1, 2, Edge::ALL)),
        (7, line(2, 3, Edge::ALL)),
        (8, line(1, 4, Edge::ALL)),
        (9, line(4, 5, Edge::ALL)),
    ]);
    let c = counts(&[(1, exact(3))]);
    assert_eq!(reads_of(&place_reads(&ir, &c, &tightest())), vec![(2, 1)]);
}

/// A READ THAT CANNOT BE WASTED RUNS BESIDE THE CHEAPEST: a statement whose
/// every neighbour is whole is read bound by all of them, and no later read
/// can change what it is bound by, so its result is used whatever the
/// others return.  `"a" { %2 { "b" } ; %4 { %5 } }`: %2 is such a statement;
/// %4 is not (%5 is pending).  When %4 is the cheapest, %2 runs beside it;
/// when %2 is, %4 waits.  Two such statements both run.
#[test]
fn a_read_that_cannot_be_wasted_runs_beside_the_cheapest() {
    let ir = ir(vec![
        (1, named(None, "\"a\"")),
        (2, st(Some(1), Role::Required, false)),
        (3, named(Some(2), "\"b\"")),
        (4, st(Some(1), Role::Required, false)),
        (5, st(Some(4), Role::Required, false)),
        (6, line(1, 2, Edge::ALL)),
        (7, line(2, 3, Edge::ALL)),
        (8, line(1, 4, Edge::ALL)),
        (9, line(4, 5, Edge::ALL)),
    ]);
    // %2's walk from "a" known past its budget: %2 is read from "b" (900
    // rows), dearer than %4 from "a" (2 rows), the cheapest.
    let mut c = counts(&[(1, exact(2)), (3, exact(900))]);
    c.walks.insert((6, FROM_P_REFS), Count::MoreThan(500_000));
    assert_eq!(
        reads_of(&place_reads(&ir, &c, &tightest())),
        vec![(2, 3), (4, 1)]
    );
    // %2 the cheapest (from "a", as cheap as %4: the lower number): %4
    // waits.
    let c = counts(&[(1, exact(2)), (3, exact(1))]);
    assert_eq!(reads_of(&place_reads(&ir, &c, &tightest())), vec![(2, 1)]);
    // "a" { %2 { "b" } ; %4 { "c" } }: both cannot be wasted.
    let ir = crate::plan::tests::ir(vec![
        (1, named(None, "\"a\"")),
        (2, st(Some(1), Role::Required, false)),
        (3, named(Some(2), "\"b\"")),
        (4, st(Some(1), Role::Required, false)),
        (5, named(Some(4), "\"c\"")),
        (6, line(1, 2, Edge::ALL)),
        (7, line(2, 3, Edge::ALL)),
        (8, line(1, 4, Edge::ALL)),
        (9, line(4, 5, Edge::ALL)),
    ]);
    let c = counts(&[(1, exact(2)), (3, exact(1)), (5, exact(1))]);
    assert_eq!(
        reads_of(&place_reads(&ir, &c, &tightest())),
        vec![(2, 1), (4, 1)]
    );
}

// ---- a cut stage is read with its neighbours (unit G1b) ----------------

/// `"a" { %2 { %3 } }`, %2 and %3 naming nothing: the leaf is unnamed.
fn chain_with_an_unnamed_leaf() -> Ir {
    ir(vec![
        (1, named(None, "\"a\"")),
        (2, st(Some(1), Role::Required, false)),
        (3, st(Some(2), Role::Required, false)),
        (4, line(1, 2, Edge::ALL)),
        (5, line(2, 3, Edge::ALL)),
    ])
}

fn cut_from(from: &[Value], ring: Option<&[Value]>) -> StageCount {
    StageCount::Cut {
        from: from.iter().copied().collect(),
        ring: ring.map(|r| r.iter().copied().collect()),
    }
}

/// A cut stage with a pending statement beyond it is read with it: one
/// ring, its pending statements %2 and %3, bound by the whole %1 it is read
/// from.
#[test]
fn a_cut_stage_with_a_pending_neighbour_is_read_in_a_ring() {
    let ir = chain_with_an_unnamed_leaf();
    let mut c = counts(&[(1, exact(1)), (2, Count::MoreThan(3))]);
    c.stages.insert(2, cut_from(&[1], None));
    let placed = place_reads(&ir, &c, &tightest());
    let Some(place::Round::Ring(ring)) = round_of(&placed) else {
        panic!("{placed:#?}");
    };
    assert_eq!((ring.around, ring.k), (2, 1));
    assert_eq!(ring.statements, vec![2, 3]);
    assert_eq!(ring.bound, vec![1]);
    assert_eq!(ring.lines, vec![4, 5]);
    assert_eq!(ring.root, 1);
    assert_eq!(ring.read.stage, Stage::Ring);
    assert!(
        matches!(ring.read.driver, Driver::Walk { from: 1, .. }),
        "{ring:#?}"
    );
    assert_eq!(ring.read.tests, vec![(2, 1), (3, 2)]);
}

/// A ring found cut is not read again on the same statements: with none
/// larger, what it read is handed on cut.
#[test]
fn a_ring_found_cut_is_not_read_again() {
    let ir = chain_with_an_unnamed_leaf();
    let mut c = counts(&[
        (1, exact(1)),
        (2, Count::MoreThan(3)),
        (3, Count::MoreThan(3)),
    ]);
    c.stages.insert(2, cut_from(&[1], Some(&[2, 3])));
    c.stages.insert(3, cut_from(&[], None));
    let placed = place_reads(&ir, &c, &tightest());
    assert_eq!(round_of(&placed), Some(&place::Round::Hand(vec![2, 3])));
}

/// A cut statement whose every neighbour is whole was read bound by all of
/// them: no ring can narrow it, so none is read, and the other cut one is
/// not ringed either (the answer is cut whatever it reads).
#[test]
fn no_ring_is_read_when_a_cut_statement_has_only_whole_neighbours() {
    // "a" { %2 { "b" } ; %4 { %5 } }
    let ir = ir(vec![
        (1, named(None, "\"a\"")),
        (2, st(Some(1), Role::Required, false)),
        (3, named(Some(2), "\"b\"")),
        (4, st(Some(1), Role::Required, false)),
        (5, st(Some(4), Role::Required, false)),
        (6, line(1, 2, Edge::ALL)),
        (7, line(2, 3, Edge::ALL)),
        (8, line(1, 4, Edge::ALL)),
        (9, line(4, 5, Edge::ALL)),
    ]);
    let mut c = counts(&[
        (1, exact(1)),
        (2, Count::MoreThan(9)),
        (3, exact(1)),
        (4, Count::MoreThan(3)),
    ]);
    c.stages.insert(2, cut_from(&[1, 3], None));
    c.stages.insert(4, cut_from(&[1], None));
    let placed = place_reads(&ir, &c, &tightest());
    assert_eq!(round_of(&placed), Some(&place::Round::Hand(vec![2, 4])));
}

/// `"a" { %2 { … { %19 { "b" } } } }`: 18 unnamed levels between two names.
fn chain_of_eighteen() -> Ir {
    let mut ops = vec![(1, named(None, "\"a\""))];
    for v in 2..=19 {
        ops.push((v, st(Some(v - 1), Role::Required, false)));
    }
    ops.push((20, named(Some(19), "\"b\"")));
    for v in 2..=20 {
        ops.push((19 + v, line(v - 1, v, Edge::ALL)));
    }
    ir(ops)
}

/// (c) A RING GROWS ONE STATEMENT FURTHER AT A TIME, WITHIN THE LIMITS OF
/// ONE READ, whatever K and D the request staged the core under: around
/// the cut %2 (read from "a"), a ring of 8 pending statements is 8 levels
/// deep from "a" and placed; the next, 9 deep, is not, and the cut
/// statements are handed on (D = 8, unit D8).
#[test]
fn a_ring_past_eight_levels_is_not_read() {
    let ir = chain_of_eighteen();
    let mut c = counts(&[
        (1, exact(1)),
        (2, Count::MoreThan(1000)),
        (19, Count::MoreThan(1000)),
        (20, exact(1)),
    ]);
    c.stages.insert(2, cut_from(&[1], None));
    c.stages.insert(19, cut_from(&[20], None));
    // The first ring: %2 with %3.
    let Some(place::Round::Ring(ring)) = round_of(&place_reads(&ir, &c, &tightest())).cloned()
    else {
        panic!("a ring");
    };
    assert_eq!((ring.around, ring.statements.clone()), (2, vec![2, 3]));
    // RULE 20 UNDER UNIT E4: the first ring is around the cut statement
    // whose ring is the cheapest read, not the one with the fewest rows
    // kept: with "a" 900 rows, the ring read up from "b" (1 row).
    let mut wide = c.clone();
    wide.own.insert(1, exact(900));
    let Some(place::Round::Ring(ring)) = round_of(&place_reads(&ir, &wide, &tightest())).cloned()
    else {
        panic!("a ring");
    };
    assert_eq!((ring.around, ring.statements.clone()), (19, vec![18, 19]));
    assert_eq!(ring.root, 20);
    // Grown to 8 pending statements, %2 to %9, 8 deep from "a".
    let tried: Vec<Value> = (2..=8).collect();
    c.stages.insert(2, cut_from(&[1], Some(&tried)));
    let Some(place::Round::Ring(ring)) = round_of(&place_reads(&ir, &c, &tightest())).cloned()
    else {
        panic!("a ring of 8");
    };
    assert_eq!(ring.statements, (2..=9).collect::<Vec<_>>());
    assert_eq!(ring.read.tests.iter().map(|t| t.1).max(), Some(8));
    // The next would be 9 deep: not read, the cut statements handed on.
    let tried: Vec<Value> = (2..=9).collect();
    c.stages.insert(2, cut_from(&[1], Some(&tried)));
    let placed = place_reads(&ir, &c, &tightest());
    assert_eq!(round_of(&placed), Some(&place::Round::Hand(vec![2, 19])));
}
