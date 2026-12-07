//! The bounded count read that says which side is smaller
//! (`index::db_diesel::SideCount`), run on fixture A
//! (`sql/test_input_a.sql`): `main` refers to `a` and `b`, `a` refers to
//! `b` twice, `d` to `e` and `f`, `f` to `g`; every function is in
//! `/main.c`.  Nothing in the engine's execution makes this read yet; these
//! tests and the plan corpus are its only callers.

use crate::execution_context::ExecutionContext;
use crate::plan::{Budgets, Count};
use crate::test_util::{get_shared_index, TEST_INPUT_A};
use index::db_diesel::{BoundedCount, CountedWalk, ExactNameMixin, NodePredicate, SideCount};
use index::edge::Edge;

fn every() -> index::edge::RefTest {
    Edge::EVERY_REFERENCE.refs().expect("references")
}

fn named(name: &str) -> NodePredicate {
    NodePredicate::leaf(ExactNameMixin::new(name))
}

/// Count each side on fixture A, under its root layers.
fn count(sides: Vec<SideCount>) -> Vec<BoundedCount> {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, async {
        let index = get_shared_index(TEST_INPUT_A).await;
        let roots = index.load_root_layers().await.expect("root layers");
        let ctx = ExecutionContext::new(roots);
        let mut out = Vec::new();
        for side in &sides {
            out.push(index.count_side(side, &ctx.eph).await.expect("the count"));
        }
        out
    })
}

/// A walk from a target counts the references to the rows' symbols: three
/// to `b`.  At its budget −1 it says "more than", at the budget and above
/// it is exact.
#[test]
fn a_walk_from_a_target_counts_references_to_its_budget() {
    let side = |budget| {
        SideCount::new(
            named("b"),
            CountedWalk::ReferencesTo(every()),
            budget,
            500_000,
        )
    };
    assert_eq!(
        count(vec![side(2), side(3), side(4), side(30_000)]),
        vec![
            BoundedCount::MoreThan(2),
            BoundedCount::Exact(3),
            BoundedCount::Exact(3),
            BoundedCount::Exact(3),
        ]
    );
}

/// An extent walk counts what the rows' extents refer to (`main`: `a` and
/// `b`; `g`: nothing) and what they hold.
#[test]
fn an_extent_walk_counts_what_the_rows_refer_to_and_hold() {
    let refs = |name: &str, budget| {
        SideCount::new(
            named(name),
            CountedWalk::ReferencesIn(every()),
            budget,
            500_000,
        )
    };
    let held = |name: &str| SideCount::new(named(name), CountedWalk::HeldBy, 500_000, 500_000);
    assert_eq!(
        count(vec![
            refs("main", 1),
            refs("main", 2),
            refs("g", 2),
            held("g"),
            held("/main.c"),
        ]),
        vec![
            BoundedCount::MoreThan(1),
            BoundedCount::Exact(2),
            BoundedCount::Exact(0),
            BoundedCount::Exact(0),
            BoundedCount::Exact(8),
        ]
    );
}

/// The statement's own rows are bounded too: past their bound the walk was
/// not all read, and the count is a lower bound of what was walked.  Every
/// instance of the fixture (eleven) under a bound of three.
#[test]
fn a_seed_past_its_bound_makes_the_count_a_lower_bound() {
    let all = || NodePredicate::and(vec![]);
    let [bounded, whole] = <[BoundedCount; 2]>::try_from(count(vec![
        SideCount::new(all(), CountedWalk::ReferencesIn(every()), 500_000, 3),
        SideCount::new(all(), CountedWalk::ReferencesIn(every()), 500_000, 500_000),
    ]))
    .unwrap();
    assert!(matches!(bounded, BoundedCount::MoreThan(_)), "{bounded:?}");
    assert!(matches!(whole, BoundedCount::Exact(_)), "{whole:?}");
}

/// The budgets the plan is placed under bound the count read: a target
/// walk at the target budget, an extent walk at the extent budget; what it
/// answers is a count the placement reads.
#[test]
fn the_budgets_bound_the_count_read() {
    let budgets = Budgets {
        target_walk: 2,
        extent_walk: 2,
        ..Budgets::default()
    };
    let counted = count(vec![
        SideCount::new(
            named("b"),
            CountedWalk::ReferencesTo(every()),
            budgets.target_walk,
            budgets.extent_walk,
        ),
        SideCount::new(
            named("main"),
            CountedWalk::ReferencesIn(every()),
            budgets.extent_walk,
            budgets.extent_walk,
        ),
    ]);
    let counts: Vec<Count> = counted.into_iter().map(Count::from).collect();
    assert_eq!(counts, vec![Count::MoreThan(2), Count::Exact(2)]);
    assert_eq!(counts[0].fits(budgets.target_walk), Some(false));
    assert_eq!(counts[1].fits(budgets.extent_walk), Some(true));
}

/// THE BOUNDED COUNT OF A LATER ALTERNATIVE (units A4e, E4): a walk counted
/// only to the bound [`crate::plan::estimate::Estimator::to_measure`] names
/// (the most rows with which it could still be cheaper) says "more than"
/// where its whole count could not win, and is exact where it could.  The
/// references to `b` are three: counted to 2 they say more than 2; to 3,
/// exactly 3.
#[test]
fn a_later_alternative_counted_to_its_bound_says_whether_it_wins() {
    let side = |bound: u64| {
        SideCount::new(
            named("b"),
            CountedWalk::ReferencesTo(every()),
            bound,
            500_000,
        )
    };
    assert_eq!(side(2).budget(), 2);
    assert_eq!(side(3).budget(), 3);
    assert_eq!(
        count(vec![side(2), side(3)]),
        vec![BoundedCount::MoreThan(2), BoundedCount::Exact(3)]
    );
}
