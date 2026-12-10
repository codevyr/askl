//! A `some` LEAF IS TESTED, NOT WALKED (unit A4f; `statement::compiled`,
//! `Nodes::tested`; `index::db_diesel::read::compiled`, "a leaf tested per
//! row").  Each test runs the compiled core and holds what it kept against
//! the oracle (`reference_answer`): every row shown is the oracle's, all of
//! them where the answer says whole.

use super::differential::{oracle_rows, within};
use super::reference_answer;
use crate::cfg::ControlFlowGraph;
use crate::diagnostic::DiagnosticKind;
use crate::execution_context::ExecutionContext;
use crate::plan::Budgets;
use crate::statement::compiled::CompiledStatement;
use crate::test_util::{
    TEST_INPUT_A, TEST_INPUT_ADVERSARIAL_CASES, TEST_INPUT_ESCALATION, TEST_INPUT_HIDDEN_CHILDREN,
    TEST_INPUT_RELATION_ROWS, TEST_INPUT_ROLE_WORDS,
};
use std::collections::{BTreeMap, BTreeSet};

type Rows = BTreeMap<(usize, usize), BTreeSet<i64>>;

/// One compiled run: the rows drawn by span, whether the answer is cut,
/// what each compiled statement kept and how (text, kept), and the
/// warnings' texts.
struct Run {
    rows: Rows,
    cut: bool,
    kept: Vec<(String, CompiledStatement)>,
    warnings: Vec<String>,
}

impl Run {
    /// What the compiled core kept of the statement written `text`.
    fn of(&self, text: &str) -> &CompiledStatement {
        let found: Vec<&CompiledStatement> = self
            .kept
            .iter()
            .filter(|(t, _)| t.trim() == text)
            .map(|(_, k)| k)
            .collect();
        assert_eq!(found.len(), 1, "`{text}` in {:?}", self.kept);
        found[0]
    }
}

fn run(fixture: &str, query: &str, read_cap: Option<usize>, budgets: Option<(u64, u64)>) -> Run {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, async {
        let index = crate::test_util::get_shared_index(fixture).await;
        let roots = index.load_root_layers().await.unwrap();
        let cfg = ControlFlowGraph::from_symbols(index);
        let ast = crate::parser::parse(query).unwrap();
        let mut statements = Vec::new();
        let _ = crate::scope::visit::<_, ()>(ast.scope(), &mut |s| {
            statements.push(s);
            Ok(true)
        });
        let mut ctx = ExecutionContext::new(roots);
        if let Some(cap) = read_cap {
            ctx.probe_cap = cap;
            ctx.eph.set_read_cap(cap);
        }
        if let Some((target_walk, extent_walk)) = budgets {
            ctx.budgets = Budgets {
                target_walk,
                extent_walk,
                ..Budgets::default()
            };
        }
        let res = ast.execute(&mut ctx, &cfg).await.unwrap();
        let mut kept = Vec::new();
        for core in &ctx.compiled.cores {
            for k in &core.kept {
                let text = statements[k.statement - 1]
                    .command()
                    .query_statement_span()
                    .as_str()
                    .to_string();
                kept.push((text, k.clone()));
            }
        }
        Run {
            rows: super::agreement::engine_rows(&res).into_iter().collect(),
            cut: res
                .warnings
                .iter()
                .any(|w| w.kind == DiagnosticKind::Truncation),
            kept,
            warnings: res.warnings.iter().map(|w| w.to_string()).collect(),
        }
    })
}

/// Every row shown is the oracle's; all of them when the answer is whole.
fn within_oracle(fixture: &str, query: &str, got: &Run) {
    let oracle = reference_answer(fixture, query).expect("the oracle answers it");
    let found = within(&got.rows, &oracle_rows(&oracle), !got.cut);
    if let Some(d) = super::agreement::unless_known(query, found) {
        panic!("`{query}` (cut: {}) against the oracle:\n{d}", got.cut);
    }
}

/// The query's `some` leaf `leaf` was tested, not walked.
fn tested<'a>(got: &'a Run, leaf: &str) -> &'a CompiledStatement {
    let k = got.of(leaf);
    assert!(
        k.tested.is_some(),
        "`{leaf}` was not tested: {:?}",
        got.kept
    );
    k
}

/// THE ROOT NOT READ WHOLE (amendment 2): a glob root past the probe cap is
/// not given by id, so its `some` leaf is walked as before A4f; the root's
/// rows run past the read cap, and the leaf, read from part of them, is cut
/// however few rows it kept.
#[test]
fn a_root_not_read_whole_keeps_the_walk_and_its_leaf_is_not_whole() {
    let q = r#"g"m*" { some func }"#;
    let got = run(TEST_INPUT_A, q, Some(1), None);
    let leaf = got.of("some func");
    assert!(leaf.tested.is_none() && !leaf.given, "{:?}", got.kept);
    let root = got.of(r#"g"m*""#);
    assert!(!root.given && root.lower_bound, "{:?}", got.kept);
    assert!(leaf.lower_bound, "{:?}", got.kept);
    within_oracle(TEST_INPUT_A, q, &got);
    // Read whole (the probe cap above its two rows), the same leaf is
    // tested, and cut by the read cap alone.
    let got = run(TEST_INPUT_A, q, Some(2), None);
    let leaf = tested(&got, "some func");
    assert!(
        got.of(r#"g"m*""#).given && leaf.lower_bound,
        "{:?}",
        got.kept
    );
    within_oracle(TEST_INPUT_A, q, &got);
}

/// TWO LEAVES UNDER ONE ROOT (amendment 4): the `some` test reduces the
/// root before the other leaf is read out from it.  Of the `vfs_*`
/// functions only `vfs_read` holds a `data` (`ret`), and only `vfs_write`
/// refers to `kfree`: no row of the root takes part in a match, and
/// `"kfree"`, whose only row relates to `vfs_write` alone, shows nothing.
#[test]
fn a_sibling_is_read_out_from_the_root_the_test_reduced() {
    let q = r#"g"vfs_*" { some has data ; "kfree" }"#;
    let got = run(TEST_INPUT_ADVERSARIAL_CASES, q, None, None);
    tested(&got, "some has data");
    assert!(!got.cut, "{:?}", got.warnings);
    assert_eq!(got.of(r#""kfree""#).rows, 0, "{:?}", got.kept);
    assert!(got.rows.values().all(|r| r.is_empty()), "{:?}", got.rows);
    within_oracle(TEST_INPUT_ADVERSARIAL_CASES, q, &got);
    // Without the sibling the root keeps `vfs_read`.
    let q = r#"g"vfs_*" { some has data }"#;
    let got = run(TEST_INPUT_ADVERSARIAL_CASES, q, None, None);
    assert_eq!(got.of(r#"g"vfs_*""#).rows, 1, "{:?}", got.kept);
    within_oracle(TEST_INPUT_ADVERSARIAL_CASES, q, &got);
}

/// THE NESTED RELATION ROW (amendment 3): the root's rows nest (the
/// directory, the file, `ops`, and `slot` inside `ops`), each kept by a
/// match of its own; `slot` HOLDS `my_read` by a relation row directly in
/// it, which is no row of `ops` or of anything around it.  The leaf's
/// references are read out from every kept row, not only the outermost, so
/// it holds `my_read`.
#[test]
fn a_relation_row_of_an_inner_root_row_reaches_the_leaf() {
    let q = r#"g"*o*" { some holds or refs func }"#;
    let got = run(TEST_INPUT_RELATION_ROWS, q, None, None);
    let leaf = tested(&got, "some holds or refs func");
    assert!(!leaf.lower_bound && !got.cut, "{:?}", got.kept);
    let ids: BTreeSet<i64> = got.rows.values().flatten().copied().collect();
    for id in [10, 20, 30] {
        assert!(ids.contains(&id), "{id} not in {:?}", got.rows);
    }
    within_oracle(TEST_INPUT_RELATION_ROWS, q, &got);
}

/// A BOUNDED TEST THAT GIVES UP: under a small extent budget the module's
/// one row is undecided after both rounds: it is dropped, the root says
/// "none found … there may be some", no undecided row is shown, and every
/// row shown is the
/// oracle's.
#[test]
fn a_test_that_gives_up_says_at_least_and_shows_no_undecided_row() {
    let q = r#"mod("modx") { some data }"#;
    let got = run(TEST_INPUT_ESCALATION, q, None, Some((3, 6)));
    let leaf = tested(&got, "some data");
    let root = got.of(r#"mod("modx")"#);
    assert!(root.lower_bound && leaf.lower_bound, "{:?}", got.kept);
    assert_eq!((root.rows, leaf.rows), (0, 0), "{:?}", got.kept);
    assert!(
        got.warnings.iter().any(|w| w.starts_with(
            r#"none found in `mod("modx")` within the read's limit; there may be some"#
        )),
        "{:?}",
        got.warnings
    );
    within_oracle(TEST_INPUT_ESCALATION, q, &got);
}

/// THE EDGES OF THE BUDGET (`Budgets::per_row_prefix`, and the test's
/// total, the extent budget): the module holds and refers to `N` rows with
/// no `data` among them; within the budget the test reads them all and the
/// module is a whole "no"; one row short it gives up.
#[test]
fn the_test_is_whole_to_its_budget_and_gives_up_past_it() {
    let b = Budgets::default();
    assert_eq!(b.per_row_prefix(1), b.extent_walk);
    assert_eq!(b.per_row_prefix(0), b.extent_walk);
    assert_eq!(b.per_row_prefix(931), 537);
    let small = Budgets {
        extent_walk: 10,
        ..Budgets::default()
    };
    assert_eq!(small.per_row_prefix(3), 3);
    assert_eq!(small.per_row_prefix(4), 2);
    assert_eq!(small.per_row_prefix(11), 0);

    let q = r#"mod("modx") { some data }"#;
    // What the module's arms read in full: the larger of its held instances
    // and its references.
    let whole_at = (1..=64)
        .find(|&extent| {
            let got = run(TEST_INPUT_ESCALATION, q, None, Some((30_000, extent)));
            !got.of(r#"mod("modx")"#).lower_bound
        })
        .expect("whole within 64 rows");
    for (extent, cut) in [
        (whole_at - 1, true),
        (whole_at, false),
        (whole_at + 1, false),
    ] {
        let got = run(TEST_INPUT_ESCALATION, q, None, Some((30_000, extent)));
        let root = got.of(r#"mod("modx")"#);
        tested(&got, "some data");
        assert_eq!(root.lower_bound, cut, "extent {extent}: {:?}", got.kept);
        within_oracle(TEST_INPUT_ESCALATION, q, &got);
    }
}

/// THE SECOND ROUND: of the seven `vfs_*` rows, `vfs_write` makes twelve
/// references and the others at most three, none to a module.  Under an
/// extent budget of 35 the first round reads 5 per row (`per_row_prefix`)
/// and leaves `vfs_write` undecided; the second gives it what the rows the
/// first decided did not read, counts its references within that, and
/// walks it: the root is a whole "no".  Under 8 (one per row) three rows
/// are left undecided, their references do not fit what is left, and the
/// root says "none found … there may be some".
#[test]
fn the_second_round_decides_what_the_first_left_undecided() {
    let q = r#"g"vfs_*" { some refs mod }"#;
    let got = run(TEST_INPUT_ADVERSARIAL_CASES, q, None, Some((30_000, 35)));
    let leaf = tested(&got, "some refs mod");
    assert_eq!(leaf.tested.map(|t| (t.per_row, t.total)), Some((5, 35)));
    assert!(
        !got.of(r#"g"vfs_*""#).lower_bound && !got.cut,
        "{:?}",
        got.kept
    );
    within_oracle(TEST_INPUT_ADVERSARIAL_CASES, q, &got);
    let got = run(TEST_INPUT_ADVERSARIAL_CASES, q, None, Some((30_000, 8)));
    assert!(got.of(r#"g"vfs_*""#).lower_bound, "{:?}", got.kept);
    within_oracle(TEST_INPUT_ADVERSARIAL_CASES, q, &got);
}

/// The relationship words, a bare `some` and a hiding word, against the
/// oracle, whole and at small read caps.
#[test]
fn every_relationship_of_a_some_leaf_agrees_with_the_oracle() {
    // (fixture, query, the leaf, the read caps: none, and one that keeps
    // the root whole and cuts the leaf)
    let cases: &[(&str, &str, &str, usize)] = &[
        (
            TEST_INPUT_ROLE_WORDS,
            r#"func("caller") { some calls func }"#,
            "some calls func",
            1,
        ),
        (
            TEST_INPUT_ADVERSARIAL_CASES,
            r#"dir("/drivers") { some has data }"#,
            "some has data",
            12,
        ),
        (
            TEST_INPUT_ADVERSARIAL_CASES,
            r#"dir("/drivers") { some refs data }"#,
            "some refs data",
            12,
        ),
        (
            TEST_INPUT_ADVERSARIAL_CASES,
            r#"dir("/drivers") { some }"#,
            "some",
            12,
        ),
        (
            TEST_INPUT_ADVERSARIAL_CASES,
            r#"dir("/drivers") { some func }"#,
            "some func",
            12,
        ),
        (
            TEST_INPUT_HIDDEN_CHILDREN,
            r#""wide" { some func hide(g"vis_1*") }"#,
            r#"some func hide(g"vis_1*")"#,
            3,
        ),
    ];
    for (fixture, q, leaf, small) in cases {
        let whole = run(fixture, q, None, None);
        let k = tested(&whole, leaf);
        assert!(!whole.cut && !k.lower_bound, "`{q}`: {:?}", whole.kept);
        within_oracle(fixture, q, &whole);
        let cut = run(fixture, q, Some(*small), None);
        let k = tested(&cut, leaf);
        assert!(k.lower_bound, "`{q}` at {small}: {:?}", cut.kept);
        within_oracle(fixture, q, &cut);
    }
}
