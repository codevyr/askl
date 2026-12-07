//! THE CORPUS MEASUREMENTS OF THE ENGINE AGAINST THE ORACLE (the report of
//! unit A5, `docs/consortium-query-algebra/A5-executor-report.md`, and the
//! runs of the units after it).  Ignored: it runs every corpus query four
//! times.  Nothing here asserts; it writes one JSON line per query:
//!
//!     ( cd askl && devenv shell -- env ASKL_A5_OUT=/path/a5.jsonl \
//!         cargo test -p askld --lib reference_answer::a5 -- --ignored --nocapture ) </dev/null
//!
//! Each query runs under the tie orders of [`ORDERS`] (they order the
//! refinement probes' equally ready neighbours), and each run is held to the
//! oracle's answer, where it has one, by the rule of A5: a whole answer is
//! the oracle's (`whole-equal`), a cut one lies within it (`cut-within`),
//! anything else is `outside`, with the differences; a run with a core of
//! two or more statements that was not compiled is `outside` too.  A query
//! that makes layers is held to the oracle over the layers its runs made
//! (unit L1, [`oracle_of_runs`]).  `ASKL_A5_BUDGETS=<target>,<extent>` runs
//! every query under those walk budgets instead of the defaults (the
//! small-budget run of the report); `ASKL_A5_BUDGETS=<target>,<extent>,<tests>,<depth>`
//! sets K and D too (an empty field keeps its default): at tests = 1 and
//! depth = 1 every core of two or more statements whose one read nests or
//! binds anything is read in stages (unit G1a).  `ASKL_A5_READ_CAP=<n>` runs
//! every query at read cap (and probe cap) `n` instead of its own, which
//! cuts stages.  Each line also carries the as-written run's rows (`rows`),
//! notices and how many of its cores were read in stages (`staged`), so two
//! runs of the harness can be compared query by query.

use super::corpus::{Case, ADVERSARIAL, CORPUS};
use super::differential::{case_line, oracle_of_runs, oracle_rows, run_with, within, Answer};
use super::ReferenceAnswer;
use crate::execution_context::TieOrder;
use crate::plan::Budgets;
use serde_json::json;
use std::collections::BTreeMap;
use std::io::Write as _;

/// The tie orders every query runs under, the as-written one first.
const ORDERS: [(TieOrder, &str); 4] = [
    (TieOrder::AsWritten, "as-written"),
    (TieOrder::Reversed, "reversed"),
    (TieOrder::Shuffled(1), "shuffle:1"),
    (TieOrder::Shuffled(2), "shuffle:2"),
];

fn budgets() -> Option<Budgets> {
    let spec = std::env::var("ASKL_A5_BUDGETS").ok()?;
    let fields: Vec<&str> = spec.split(',').map(str::trim).collect();
    assert!(
        fields.len() == 2 || fields.len() == 4,
        "ASKL_A5_BUDGETS=<target>,<extent>[,<tests>,<depth>]"
    );
    let mut budgets = Budgets::default();
    let field = |at: usize| fields.get(at).copied().filter(|f| !f.is_empty());
    if let Some(f) = field(0) {
        budgets.target_walk = f.parse().expect("target walk");
    }
    if let Some(f) = field(1) {
        budgets.extent_walk = f.parse().expect("extent walk");
    }
    if let Some(f) = field(2) {
        budgets.tests = f.parse().expect("tests");
    }
    if let Some(f) = field(3) {
        budgets.depth = f.parse().expect("depth");
    }
    Some(budgets)
}

/// The read cap every query runs at instead of its own
/// (`ASKL_A5_READ_CAP`).
fn read_cap() -> Option<usize> {
    std::env::var("ASKL_A5_READ_CAP")
        .ok()
        .map(|c| c.trim().parse().expect("ASKL_A5_READ_CAP=<n>"))
}

/// One run held to the oracle: its class and, where it is outside the rule
/// or refused, why.
fn class_of(
    oracle: &Result<ReferenceAnswer, String>,
    run: &anyhow::Result<Answer>,
) -> (&'static str, Option<String>) {
    match (oracle, run) {
        (Err(_), _) => ("not-supported", None),
        (Ok(_), Err(e)) => ("refused", Some(e.to_string())),
        (Ok(_), Ok(r)) if r.compiled < r.cores => (
            "outside",
            Some("a core of two or more statements was not compiled".to_string()),
        ),
        (Ok(o), Ok(r)) => match within(&r.rows, &oracle_rows(o), !r.cut) {
            None if r.cut => ("cut-within", None),
            None => ("whole-equal", None),
            Some(d) => ("outside", Some(d)),
        },
    }
}

fn same(x: &anyhow::Result<Answer>, y: &anyhow::Result<Answer>) -> bool {
    match (x, y) {
        (Ok(x), Ok(y)) => x.rows == y.rows && x.cut == y.cut,
        (Err(x), Err(y)) => x.to_string() == y.to_string(),
        _ => false,
    }
}

#[test]
#[ignore = "the corpus measurements: slow, asserts nothing, writes ASKL_A5_OUT"]
fn the_engine_measured_against_the_oracle() {
    let out_path = std::env::var("ASKL_A5_OUT")
        .unwrap_or_else(|_| std::env::temp_dir().join("a5.jsonl").display().to_string());
    let budgets = budgets();
    let cap = read_cap();
    let mut out = std::fs::File::create(&out_path).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    let cases: Vec<Case> = CORPUS
        .iter()
        .chain(ADVERSARIAL.iter())
        .map(|c| Case {
            test: c.test,
            fixture: c.fixture,
            query: c.query,
            read_cap: cap.or(c.read_cap),
            probe_cap: if cap.is_some() { None } else { c.probe_cap },
        })
        .collect();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    local.block_on(&rt, async {
        let mut indexes: BTreeMap<&str, index::db_diesel::Index> = BTreeMap::new();
        for case in &cases {
            if !indexes.contains_key(case.fixture) {
                let index = crate::test_util::get_shared_index(case.fixture).await;
                indexes.insert(case.fixture, index);
            }
            let index = indexes[case.fixture].clone();
            let mut runs = Vec::new();
            for (order, _) in ORDERS {
                runs.push(run_with(index.clone(), case, order, budgets).await);
            }
            // The oracle reads the layers the runs made, when the query
            // makes any (unit L1).
            let oracle = oracle_of_runs(case, &runs.iter().collect::<Vec<_>>());
            let mut classes = serde_json::Map::new();
            for ((_, name), run) in ORDERS.iter().zip(&runs) {
                let (c, details) = class_of(&oracle, run);
                classes.insert(name.to_string(), json!({ "class": c, "details": details }));
                if *name == "as-written" {
                    *counts.entry(c.to_string()).or_default() += 1;
                }
            }
            let first = runs[0].as_ref().ok();
            let line = json!({
                "case": case_line(case),
                "test": case.test,
                "fixture": case.fixture,
                "query": case.query,
                "read_cap": case.read_cap,
                "probe_cap": case.probe_cap,
                "oracle": oracle.as_ref().err().map(|e| e.to_string()),
                "layered": first.is_some_and(|r| !r.layers.is_empty()),
                "classes": classes,
                "orders_agree": runs.iter().all(|r| same(r, &runs[0])),
                "cut": first.map(|r| r.cut),
                "orders_cut": runs.iter().map(|r| r.as_ref().ok().map(|r| r.cut)).collect::<Vec<_>>(),
                "compiled": first.map(|r| r.compiled),
                "cores": first.map(|r| r.cores),
                "staged": first.map(|r| r.staged),
                "rows": first.map(|r| r.rows.iter().map(|(span, rows)| json!([span.0, span.1, rows])).collect::<Vec<_>>()),
                "notices": first.map(|r| r.notices.clone()),
                "error": runs[0].as_ref().err().map(|e| e.to_string()),
            });
            writeln!(out, "{line}").unwrap();
        }
    });
    println!(
        "A5: {} queries, budgets {budgets:?}, as-written classes {counts:#?}; lines in {out_path}",
        cases.len()
    );
}
