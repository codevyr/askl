//! THE MEASUREMENTS OF UNIT A5 (the report comparing the two executors of a
//! core, `docs/consortium-query-algebra/A5-executor-report.md`).  Ignored:
//! it runs every corpus query sixteen times.  Nothing here asserts; it
//! writes one JSON line per query for the report's tables:
//!
//!     ( cd askl && devenv shell -- env ASKL_A5_OUT=/path/a5.jsonl \
//!         cargo test -p askld --lib reference_answer::a5 -- --ignored --nocapture ) </dev/null
//!
//! Each query runs with the switch off (the worklist) and on (the compiled
//! core) under the tie orders of [`ORDERS`]; the oracle's answer, where it
//! has one, classifies every switch-on run by the rule of A5 against all the
//! switch-off runs together ([`classify_orders`]: the orders agree when all
//! of them do).  Where the oracle has none, the two executors are compared
//! with each other only.  A query that makes layers is held to the oracle
//! over the layers its runs made (unit L1, [`oracle_of_runs`]); every run,
//! switch on first then off, each in the order of [`ORDERS`], is also held
//! to the oracle directly (`oracle_check`: `null` where a whole answer
//! equals it or a cut one is within it).  `ASKL_A5_BUDGETS=<target>,<extent>` runs every
//! query under those walk budgets instead of the defaults (the small-budget
//! run of the report).

use super::corpus::{Case, ADVERSARIAL, CORPUS};
use super::differential::{
    case_line, classify_orders, oracle_of_runs, oracle_rows, run_with, within, Answer, Class,
};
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
    let (target, extent) = spec
        .split_once(',')
        .expect("ASKL_A5_BUDGETS=<target>,<extent>");
    Some(Budgets {
        target_walk: target.trim().parse().expect("target walk"),
        extent_walk: extent.trim().parse().expect("extent walk"),
        ..Budgets::default()
    })
}

fn class_name(class: &Class) -> (&'static str, Option<String>) {
    match class {
        Class::A => ("a", None),
        Class::B => ("b", None),
        Class::C => ("c", None),
        Class::Fallback(why) => (
            "fallback",
            Some(
                why.iter()
                    .map(|w| format!("{}: {w}", w.token().meaning()))
                    .collect::<Vec<_>>()
                    .join(" | "),
            ),
        ),
        Class::NothingToCompile => ("no-core", None),
        Class::Optional { cut, fallbacks } => (
            if *cut {
                "optional-cut-within"
            } else {
                "optional-whole-oracle"
            },
            Some(
                fallbacks
                    .iter()
                    .map(|w| format!("{}: {w}", w.token().meaning()))
                    .collect::<Vec<_>>()
                    .join(" | "),
            ),
        ),
        Class::NotSupported => ("not-supported", None),
        Class::Refused => ("refused", None),
        Class::Finding(d) => ("outside", Some(d.clone())),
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
#[ignore = "unit A5's measurements: slow, asserts nothing, writes ASKL_A5_OUT"]
fn the_two_executors_compared_for_a5() {
    let out_path = std::env::var("ASKL_A5_OUT")
        .unwrap_or_else(|_| std::env::temp_dir().join("a5.jsonl").display().to_string());
    let budgets = budgets();
    let mut out = std::fs::File::create(&out_path).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    let cases: Vec<&Case> = CORPUS.iter().chain(ADVERSARIAL.iter()).collect();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    local.block_on(&rt, async {
        let mut indexes: BTreeMap<&str, index::db_diesel::Index> = BTreeMap::new();
        for case in &cases {
            if !indexes.contains_key(case.fixture) {
                let index = crate::test_util::get_shared_index(case.fixture).await;
                indexes.insert(case.fixture, index);
            }
            let index = indexes[case.fixture].clone();
            let mut olds = Vec::new();
            let mut news = Vec::new();
            for (order, _) in ORDERS {
                olds.push(run_with(index.clone(), case, order, false, budgets).await);
                news.push(run_with(index.clone(), case, order, true, budgets).await);
            }
            // The oracle reads the layers the runs made, when the query
            // makes any (unit L1).
            let runs: Vec<&anyhow::Result<Answer>> = news.iter().chain(olds.iter()).collect();
            let oracle = oracle_of_runs(case, &runs);
            // Every run held to the oracle directly, as the rule of
            // `agreement.rs` reads it: a whole answer equal to the oracle's,
            // a cut one within it.  Reported, not classified.
            let oracle_check: Vec<Option<String>> = match &oracle {
                Ok(o) => {
                    let want = oracle_rows(o);
                    news.iter()
                        .chain(olds.iter())
                        .map(|r| match r {
                            Ok(r) => within(&r.rows, &want, !r.cut),
                            Err(e) => Some(format!("refused: {e}")),
                        })
                        .collect()
                }
                Err(_) => Vec::new(),
            };
            let old_orders_agree = olds.iter().all(|o| same(o, &olds[0]));
            let new_orders_agree = news.iter().all(|n| same(n, &news[0]));
            let mut classes = serde_json::Map::new();
            for ((_, name), new) in ORDERS.iter().zip(&news) {
                let class = match (&oracle, new) {
                    (Err(_), _) => Class::NotSupported,
                    (Ok(oracle), Ok(new)) if olds.iter().all(|o| o.is_ok()) => {
                        let olds: Vec<&Answer> = olds.iter().map(|o| o.as_ref().unwrap()).collect();
                        classify_orders(oracle, &olds, new)
                    }
                    (Ok(_), Err(e))
                        if olds[0].as_ref().err().map(|o| o.to_string()) == Some(e.to_string()) =>
                    {
                        Class::Refused
                    }
                    _ => Class::Finding("    an executor failed".to_string()),
                };
                let (c, details) = class_name(&class);
                classes.insert(name.to_string(), json!({ "class": c, "details": details }));
                if *name == "as-written" {
                    *counts.entry(c.to_string()).or_default() += 1;
                }
            }
            let ok = |a: &anyhow::Result<Answer>| a.as_ref().ok().cloned();
            let (old, new) = (ok(&olds[0]), ok(&news[0]));
            let row_diff = match (&old, &new) {
                (Some(o), Some(n)) => within(&n.rows, &o.rows, true),
                _ => None,
            };
            let line = json!({
                "case": case_line(case),
                "test": case.test,
                "fixture": case.fixture,
                "query": case.query,
                "read_cap": case.read_cap,
                "probe_cap": case.probe_cap,
                "oracle": oracle.as_ref().err().map(|e| e.to_string()),
                "layered": news[0].as_ref().is_ok_and(|n| !n.layers.is_empty()),
                "oracle_check": oracle_check,
                "classes": classes,
                "old_orders_agree": old_orders_agree,
                "new_orders_agree": new_orders_agree,
                "old_new_equal": same(&olds[0], &news[0]),
                "row_diff": row_diff,
                "old_cut": old.as_ref().map(|o| o.cut),
                "new_cut": new.as_ref().map(|n| n.cut),
                "old_orders_cut": olds.iter().map(|o| o.as_ref().ok().map(|o| o.cut)).collect::<Vec<_>>(),
                "new_orders_cut": news.iter().map(|n| n.as_ref().ok().map(|n| n.cut)).collect::<Vec<_>>(),
                "compiled": new.as_ref().map(|n| n.compiled),
                "fallbacks": new.as_ref().map(|n| n.fallbacks.iter().map(|w| w.to_string()).collect::<Vec<_>>()),
                "old_notices": old.as_ref().map(|o| o.notices.clone()),
                "new_notices": new.as_ref().map(|n| n.notices.clone()),
                "old_error": olds[0].as_ref().err().map(|e| e.to_string()),
                "new_error": news[0].as_ref().err().map(|e| e.to_string()),
            });
            writeln!(out, "{line}").unwrap();
        }
    });
    println!(
        "A5: {} queries, budgets {budgets:?}, as-written classes {counts:#?}; lines in {out_path}",
        cases.len()
    );
}
